//! The decoded text of files, kept between the answers of one server. A kept text is used only when the file's size,
//! write time and change time are those it was read with, and both times were already older than `RACY_NS` then: a
//! write within the clock's step of a read may not move them. The change time moves with every write, also when a tool
//! puts the write time back.

use crate::confine::{ReadError, Root, mtime_ns};
use crate::index::{Decoded, decode, hash};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Decoded text kept in memory; past it a file is read for one answer and not kept.
const MOST_BYTES: usize = 128 << 20;
/// Code and documents past the indexing size cap are still read as text, up to this many times the cap.
pub(super) const LARGE_TIMES: u64 = 8;
const RACY_NS: i64 = 2_000_000_000;

#[derive(Debug, Default)]
pub struct Cache {
    entries: Mutex<HashMap<String, Arc<Entry>>>,
    bytes: AtomicUsize,
}

#[derive(Debug)]
pub(super) struct Entry {
    stat: Stat,
    read_at: i64,
    /// BLAKE3 of the raw bytes, as the graph records it.
    pub hash: String,
    pub text: String,
    pub starts: Vec<usize>,
    /// The parts of the text that are not plain code, once an answer asked for them.
    pub lex: OnceLock<super::lex::Lex>,
}

impl Entry {
    /// The text and its line starts. The lex made later is not counted: it grows with the text.
    fn size(&self) -> usize {
        self.text.len() + self.starts.len() * size_of::<usize>()
    }
}

/// Size, last write time and change time of a file itself, from a handle: no content is read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Stat {
    size: u64,
    mtime: i64,
    ctime: i64,
}

#[cfg(windows)]
fn stat(path: &std::path::Path) -> Option<Stat> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FileBasicInfo, GetFileInformationByHandleEx,
    };
    let file = std::fs::File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    let mut basic = FILE_BASIC_INFO::default();
    // SAFETY: the handle is open for the call, and `basic` is writable storage of the size given.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            (&raw mut basic).cast(),
            u32::try_from(size_of::<FILE_BASIC_INFO>()).ok()?,
        )
    };
    // 100 ns since 1601 to ns since 1970
    (ok != 0).then(|| Stat {
        size: meta.len(),
        mtime: mtime_ns(&meta),
        ctime: (basic.ChangeTime - 116_444_736_000_000_000).saturating_mul(100),
    })
}

#[cfg(not(windows))]
fn stat(path: &std::path::Path) -> Option<Stat> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path).ok()?;
    Some(Stat {
        size: meta.len(),
        mtime: mtime_ns(&meta),
        ctime: meta.ctime() * 1_000_000_000 + meta.ctime_nsec(),
    })
}

fn now_ns() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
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

impl Cache {
    /// The file as it is now, or why it cannot be read. `large` reads past the indexing size cap.
    pub(super) fn load(
        &self,
        root: &Root,
        path: &str,
        large: bool,
    ) -> Result<Arc<Entry>, &'static str> {
        let kept = self.lock().get(path).cloned();
        if let Some(entry) = kept {
            if stat(&root.path().join(path)) == Some(entry.stat)
                && entry
                    .stat
                    .mtime
                    .max(entry.stat.ctime)
                    .saturating_add(RACY_NS)
                    < entry.read_at
            {
                return Ok(entry);
            }
            self.drop_entry(path);
        }
        #[cfg(feature = "index-diagnostics")]
        let _rebuild = crate::diagnostics::phase("answer_source_cache_load");
        #[cfg(feature = "index-diagnostics")]
        crate::diagnostics::count("answer_source_cache_loads", 1);
        let read_at = now_ns();
        // Before the read: a write between the two leaves the older stat, so the next answer reads again.
        let seen = stat(&root.path().join(path));
        let mut max = crate::settings::get().graph.inputs.max_file_bytes;
        if large {
            max = max.saturating_mul(LARGE_TIMES);
        }
        let file = root.read_up_to(path, max).map_err(|e| match e {
            ReadError::Refused(refusal) => refusal.as_str(),
            ReadError::Io(_) => "unreadable",
        })?;
        let Decoded::Text { text, .. } = decode(&file.bytes) else {
            return Err("unsupported_encoding");
        };
        let entry = Arc::new(Entry {
            stat: seen.ok_or("unreadable")?,
            read_at,
            hash: hash(&file.bytes),
            starts: line_starts(&text),
            text,
            lex: OnceLock::new(),
        });
        self.keep(path, &entry);
        Ok(entry)
    }

    fn keep(&self, path: &str, entry: &Arc<Entry>) {
        let size = entry.size();
        if self.bytes.load(Ordering::Relaxed).saturating_add(size) <= MOST_BYTES {
            self.bytes.fetch_add(size, Ordering::Relaxed);
            if let Some(old) = self.lock().insert(path.to_owned(), entry.clone()) {
                self.bytes.fetch_sub(old.size(), Ordering::Relaxed);
            }
        }
    }

    /// Drops what is not among `paths`: the files that are gone.
    pub(super) fn retain(&self, paths: &HashSet<&str>) {
        let mut entries = self.lock();
        entries.retain(|path, entry| {
            let keep = paths.contains(path.as_str());
            if !keep {
                self.bytes.fetch_sub(entry.size(), Ordering::Relaxed);
            }
            keep
        });
    }

    fn drop_entry(&self, path: &str) {
        if let Some(entry) = self.lock().remove(path) {
            self.bytes.fetch_sub(entry.size(), Ordering::Relaxed);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Entry>>> {
        // A panic while the lock was held leaves whole entries only.
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_text_is_read_again_when_only_the_change_time_moved() {
        let dir = std::env::temp_dir().join(format!("provemap cache {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.rs");
        std::fs::write(&path, "fn one() {}\n").unwrap();
        let root = Root::new(&dir).unwrap();
        let cache = Cache::default();
        // only a file older than the racy window is kept for good
        std::thread::sleep(std::time::Duration::from_millis(2100));
        let first = cache.load(&root, "a.rs", false).unwrap();
        assert!(Arc::ptr_eq(
            &first,
            &cache.load(&root, "a.rs", false).unwrap()
        ));
        // the same size, and the write time put back
        let written = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, "fn two() {}\n").unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(written).unwrap();
        drop(file);
        assert_eq!(
            cache.load(&root, "a.rs", false).unwrap().text,
            "fn two() {}\n"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_text_kept_twice_is_counted_once() {
        let dir = std::env::temp_dir().join(format!("provemap cache twice {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.rs"), "fn one() {}\n").unwrap();
        let root = Root::new(&dir).unwrap();
        let cache = Cache::default();
        // as when two answers miss the same file at once
        let entry = cache.load(&root, "a.rs", false).unwrap();
        cache.keep("a.rs", &entry);
        assert_eq!(cache.bytes.load(Ordering::Relaxed), entry.size());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
