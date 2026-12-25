//! Confined filesystem access (docs/architecture.md §3 "Confined filesystem access", §10 "Path confinement"). Every
//! read of repository content goes through [`Root`].

use std::fmt;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::UNIX_EPOCH;

/// Files larger than this are listed as skipped (architecture §10).
pub const MAX_FILE: u64 = 4 << 20;

/// Why a path is refused or skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Refusal {
    /// An empty, `.` or `..` component, or a character Windows does not allow in names.
    Syntax,
    /// A `:` in a component: an alternate data stream (or a drive in a relative path).
    StreamName,
    ReservedName,
    TrailingDotOrSpace,
    UncOrDevice,
    OutsideRoot,
    /// A symbolic link, junction or other reparse point, on the path or as the file.
    ReparsePoint,
    /// A cloud placeholder (recall on open or data access, or offline); never opened.
    Placeholder,
    TooLarge,
    NotAFile,
    Missing,
}

impl Refusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Refusal::Syntax => "syntax",
            Refusal::StreamName => "stream_name",
            Refusal::ReservedName => "reserved_name",
            Refusal::TrailingDotOrSpace => "trailing_dot_or_space",
            Refusal::UncOrDevice => "unc_or_device",
            Refusal::OutsideRoot => "outside_root",
            Refusal::ReparsePoint => "reparse_point",
            Refusal::Placeholder => "placeholder",
            Refusal::TooLarge => "too_large",
            Refusal::NotAFile => "not_a_file",
            Refusal::Missing => "missing",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("refused: {0}")]
    Refused(Refusal),
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl From<Refusal> for ReadError {
    fn from(r: Refusal) -> Self {
        ReadError::Refused(r)
    }
}

/// A file read once: its canonical root-relative path (`/`-separated, long names, on-disk case) and its bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRead {
    pub rel: String,
    pub bytes: Vec<u8>,
    pub size: u64,
    pub mtime_ns: i64,
    /// Hard links to the file; another name's directory entry is not refreshed when the file changes through one.
    pub links: u32,
}

/// One-to-one simple upper-casing, close to NTFS's case table (no "ß" → "SS" expansion).
pub fn fold_case(s: &str) -> String {
    s.chars()
        .map(|c| {
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(u), None) => u,
                _ => c,
            }
        })
        .collect()
}

fn is_reserved(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    match upper.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        _ => {
            (upper.starts_with("COM") || upper.starts_with("LPT"))
                && matches!(
                    &upper[3..],
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
        }
    }
}

/// The syntax rules for one path component (architecture §10).
pub fn check_component(c: &str) -> Result<(), Refusal> {
    if c.is_empty() || c == "." || c == ".." {
        return Err(Refusal::Syntax);
    }
    if c.contains(':') {
        return Err(Refusal::StreamName);
    }
    if c.chars()
        .any(|ch| ch < ' ' || matches!(ch, '<' | '>' | '"' | '/' | '\\' | '|' | '?' | '*'))
    {
        return Err(Refusal::Syntax);
    }
    if c.ends_with('.') || c.ends_with(' ') {
        return Err(Refusal::TrailingDotOrSpace);
    }
    // the stem before the first dot, as Win32 reads it (trailing spaces dropped)
    let stem = c.split('.').next().unwrap_or(c).trim_end_matches(' ');
    if is_reserved(stem) {
        return Err(Refusal::ReservedName);
    }
    Ok(())
}

/// Checks a root-relative `/`-separated path and returns its components.
pub fn check_rel(rel: &str) -> Result<Vec<&str>, Refusal> {
    let parts: Vec<&str> = rel.split('/').collect();
    for part in &parts {
        check_component(part)?;
    }
    Ok(parts)
}

/// A repository root: the only directory provemap reads below.
#[derive(Clone, Debug)]
pub struct Root {
    path: PathBuf,
    folded: Vec<String>,
}

/// The components of an absolute local path: the drive (or `/`) and the names. UNC and device forms are refused;
/// `\\?\C:\\` forms are read as `C:\\`.
pub(crate) fn local_components(path: &Path) -> Result<Vec<String>, Refusal> {
    let mut out = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(p) => match p.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => out.push(format!("{}:", d as char)),
                _ => return Err(Refusal::UncOrDevice),
            },
            Component::RootDir => {
                if out.is_empty() {
                    out.push("/".into());
                }
            }
            Component::Normal(name) => out.push(name.to_str().ok_or(Refusal::Syntax)?.to_string()),
            Component::CurDir | Component::ParentDir => return Err(Refusal::Syntax),
        }
    }
    if out.is_empty() || !(out[0] == "/" || out[0].ends_with(':')) {
        return Err(Refusal::OutsideRoot);
    }
    Ok(out)
}

/// Resolve only a local drive path, before probing any part of it.
pub fn local_path(path: &Path) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for part in local_components(path)
        .map_err(|_| io::ErrorKind::InvalidInput)?
        .iter()
        .skip(1)
    {
        check_component(part).map_err(|_| io::ErrorKind::InvalidInput)?;
    }
    Ok(())
}

/// Read a bounded private input outside the project, pinning each ancestor while it is checked.
pub fn user_file(
    home: &Path,
    root: &Root,
    name: &str,
    max: u64,
) -> Result<Option<Vec<u8>>, ReadError> {
    local_path(home)?;
    check_component(name)?;
    let mut pins = Vec::new();
    let mut dirs: Vec<_> = home.ancestors().collect();
    dirs.reverse();
    for dir in dirs {
        match std::fs::symlink_metadata(dir) {
            Ok(meta) if meta.is_dir() => (),
            Ok(_) => return Err(Refusal::OutsideRoot.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        let pin = crate::pin::Pin::open(dir, false).map_err(|_| Refusal::OutsideRoot)?;
        if fold_case(&strip_verbatim(dir).to_string_lossy())
            != fold_case(&pin.path().to_string_lossy())
            || probe_attributes(&dir.join(".git"))?.is_some()
        {
            return Err(Refusal::OutsideRoot.into());
        }
        pins.push(pin);
    }
    if crate::data_dir::overlaps(&strip_verbatim(home), root.path())
        .map_err(|_| Refusal::OutsideRoot)?
    {
        return Err(Refusal::OutsideRoot.into());
    }
    let path = home.join(name);
    let (file, final_path) = match platform::open(&path) {
        Err(ReadError::Refused(Refusal::Missing)) => return Ok(None),
        other => other?,
    };
    if platform::links(&file)? != 1
        || fold_case(&strip_verbatim(&path).to_string_lossy())
            != fold_case(&strip_verbatim(&final_path).to_string_lossy())
    {
        return Err(Refusal::OutsideRoot.into());
    }
    let mut data = Vec::new();
    file.take(max.saturating_add(1)).read_to_end(&mut data)?;
    if data.len() as u64 > max {
        return Err(Refusal::TooLarge.into());
    }
    Ok(Some(data))
}

impl Root {
    /// Opens the root: its final path (links resolved, long names) is the confinement boundary.
    pub fn new(dir: &Path) -> io::Result<Root> {
        let path = platform::final_dir(dir)?;
        let comps = local_components(&path).map_err(|r| {
            io::Error::new(io::ErrorKind::InvalidInput, format!("root refused: {r}"))
        })?;
        Ok(Root {
            folded: comps.iter().map(|c| fold_case(c)).collect(),
            path: strip_verbatim(&path),
        })
    }

    /// The root's final path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The absolute path of checked components.
    fn join(&self, parts: &[&str]) -> PathBuf {
        parts.iter().fold(self.path.clone(), |p, c| p.join(c))
    }

    /// The components of an absolute path below the root, before any syntax rule: the root boundary is compared as
    /// the file system does (case-insensitively), and nothing is read. Refuses paths outside the root.
    pub(crate) fn components_below(&self, abs: &Path) -> Result<Vec<String>, Refusal> {
        let mut comps = local_components(abs)?;
        let n = self.folded.len();
        if comps.len() <= n
            || comps[..n]
                .iter()
                .zip(&self.folded)
                .any(|(a, b)| fold_case(a) != *b)
        {
            return Err(Refusal::OutsideRoot);
        }
        Ok(comps.split_off(n))
    }

    /// The root-relative path of an absolute path, after the syntax rules; refuses paths outside the root.
    pub fn rel_of(&self, abs: &Path) -> Result<String, Refusal> {
        let rest = self.components_below(abs)?;
        for c in &rest {
            check_component(c)?;
        }
        Ok(rest.join("/"))
    }

    /// Refuses a path whose directories below the root include a reparse point or a placeholder. Each directory is
    /// checked from the root down by its own directory entry, so nothing behind a link is touched (a link to a UNC
    /// target would otherwise reach the network).
    fn check_dirs(&self, parts: &[&str]) -> Result<(), ReadError> {
        const DIRECTORY: u32 = 0x10;
        for i in 0..parts.len().saturating_sub(1) {
            match platform::attributes(&self.join(&parts[..=i]))? {
                None => return Err(Refusal::Missing.into()),
                Some((a, t)) => {
                    if let Some(r) = attribute_refusal(a, t) {
                        return Err(r.into());
                    }
                    if a & DIRECTORY == 0 {
                        return Err(Refusal::Missing.into());
                    }
                }
            }
        }
        Ok(())
    }

    /// The refusal of the entry itself (a reparse point or a placeholder), read from its directory entry. Its parent
    /// directories must already be checked.
    pub fn entry_refusal(&self, rel: &str) -> Option<Refusal> {
        let parts = check_rel(rel).ok()?;
        match platform::attributes(&self.join(&parts)) {
            Ok(Some((a, t))) => attribute_refusal(a, t),
            _ => None,
        }
    }

    /// The other names, inside the root, of a file with several hard links.
    // shortcut: a change made only through a name no watcher event or walk reaches (outside the root, or ignored while
    // provemap is stopped) goes unseen until an admitted name's size or mtime changes; refuse multi-link files, or
    // exempt them from the sweep's prefilter, if that case matters.
    pub fn other_names(&self, rel: &str) -> Vec<String> {
        let Ok(parts) = check_rel(rel) else {
            return vec![];
        };
        if self.check_dirs(&parts).is_err() {
            return vec![];
        }
        platform::names(&self.join(&parts))
            .into_iter()
            .filter_map(|p| self.rel_of(&p).ok())
            .filter(|r| r != rel)
            .collect()
    }

    /// An existing relative path as its directories store it (on Windows: their case, long names for 8.3 aliases),
    /// or `None` when it does not exist or runs through a reparse point or placeholder. Nothing behind a link is
    /// touched: each directory is checked before the entries below it are looked up.
    pub fn disk_rel(&self, rel: &str) -> Option<String> {
        let parts = check_rel(rel).ok()?;
        let mut names = Vec::with_capacity(parts.len());
        for i in 0..parts.len() {
            let path = self.join(&parts[..=i]);
            if i + 1 < parts.len() {
                let (a, t) = platform::attributes(&path).ok()??;
                if attribute_refusal(a, t).is_some() {
                    return None;
                }
            }
            names.push(platform::entry_name(&path).ok()??);
        }
        Some(names.join("/"))
    }

    /// Whether a relative path names an existing entry, decided without opening it.
    fn attributes(&self, rel: &str) -> Result<Option<(u32, u32)>, ReadError> {
        let parts = check_rel(rel)?;
        match self.check_dirs(&parts) {
            Ok(()) => {}
            Err(ReadError::Refused(Refusal::Missing)) => return Ok(None),
            Err(e) => return Err(e),
        }
        Ok(platform::attributes(&self.join(&parts))?)
    }

    pub fn exists(&self, rel: &str) -> Result<bool, ReadError> {
        Ok(self.attributes(rel)?.is_some())
    }

    /// A nested `.git` directory or worktree marker, without following the marker's contents.
    pub(crate) fn repository_marker(&self, rel: &str) -> Result<bool, ReadError> {
        const DIRECTORY: u32 = 0x10;
        let Some((attributes, tag)) = self.attributes(rel)? else {
            return Ok(false);
        };
        if attributes & DIRECTORY != 0 || attribute_refusal(attributes, tag).is_some() {
            return Ok(true);
        }
        // Clashes with an exclusive writer even when the directory entry is visible.
        match self.read_up_to(rel, 0) {
            Ok(_) | Err(ReadError::Refused(Refusal::TooLarge)) => Ok(true),
            Err(ReadError::Refused(Refusal::Missing)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Where a link inside the root points, as a root-relative path, when that lies inside the root: read from the
    /// link's own reparse data, never through it (§3). `None` when the target is outside the root or cannot be read,
    /// or the entry is not a link.
    pub fn link_target(&self, rel: &str) -> Option<String> {
        let parts = check_rel(rel).ok()?;
        self.check_dirs(&parts).ok()?;
        // a placeholder is never opened
        if self.entry_refusal(rel)? != Refusal::ReparsePoint {
            return None;
        }
        let link = self.join(&parts);
        let target = std::fs::read_link(&link).ok()?;
        let target = if target.is_absolute() {
            target
        } else {
            link.parent()?.join(target)
        };
        let mut abs = PathBuf::new();
        for c in target.components() {
            match c {
                Component::ParentDir => {
                    abs.pop();
                }
                Component::CurDir => {}
                c => abs.push(c),
            }
        }
        // an 8.3 alias may hide what the target is (a `node_modules`): such a target counts as outside
        self.rel_of(&abs)
            .ok()
            .filter(|t| !t.split('/').any(|c| c.contains('~')))
    }

    /// The `node_modules` directories in the root's ancestors (the read-only exception of architecture §3), nearest
    /// first, named `../node_modules`, `../../node_modules` and so on: each opened as a root of its own, whose reads
    /// are confined to it, or `None` when it is a link or placeholder (nothing may enter it) or cannot be opened. Only
    /// the directory entry of each `node_modules` is looked at here.
    pub fn ancestor_packages(&self) -> Vec<(String, io::Result<Option<Root>>)> {
        const DIRECTORY: u32 = 0x10;
        let mut out = vec![];
        let mut up = String::new();
        for dir in self.path.ancestors().skip(1) {
            up.push_str("../");
            let packages = dir.join("node_modules");
            let open = match platform::attributes(&packages) {
                Ok(None) => continue,
                Ok(Some((a, t))) if attribute_refusal(a, t).is_none() => {
                    if a & DIRECTORY == 0 {
                        continue; // a file: tsc looks for a directory
                    }
                    Root::new(&packages).map(Some)
                }
                Ok(Some(_)) => Ok(None),
                Err(e) => Err(e),
            };
            out.push((format!("{up}node_modules"), open));
        }
        out
    }

    /// Whether a relative path names a directory (not a link to one), decided without opening it.
    pub fn is_dir(&self, rel: &str) -> Result<bool, ReadError> {
        const DIRECTORY: u32 = 0x10;
        Ok(
            matches!(self.attributes(rel)?, Some((a, t)) if a & DIRECTORY != 0
            && attribute_refusal(a, t).is_none()),
        )
    }

    /// Whether a relative path names an ordinary file (no directory, link or placeholder), decided without opening it.
    pub fn is_file(&self, rel: &str) -> Result<bool, ReadError> {
        const DIRECTORY: u32 = 0x10;
        Ok(
            matches!(self.attributes(rel)?, Some((a, t)) if a & DIRECTORY == 0
            && attribute_refusal(a, t).is_none()),
        )
    }

    /// A path as a caller names it — absolute, or relative with `/` (or `\\` on Windows) — as a checked relative path.
    pub fn to_rel(&self, path: &str) -> Result<String, Refusal> {
        let p = Path::new(path);
        if p.is_absolute() || p.has_root() || path.starts_with(r"\\") {
            return self.rel_of(p);
        }
        let rel = if cfg!(windows) {
            path.replace('\\', "/")
        } else {
            path.to_string()
        };
        check_rel(&rel)?;
        Ok(rel)
    }

    /// Reads a file once, refusing everything §10 refuses. The returned `rel` is canonical.
    pub fn read(&self, rel: &str) -> Result<FileRead, ReadError> {
        self.read_up_to(rel, crate::settings::get().graph.inputs.max_file_bytes)
    }

    /// The first `most` bytes of a file, refused as [Root::read] refuses one; its size does not matter.
    pub(crate) fn head(&self, rel: &str, most: usize) -> Result<Vec<u8>, ReadError> {
        let parts = check_rel(rel)?;
        self.check_dirs(&parts)?;
        let (file, final_path) = platform::open(&self.join(&parts))?;
        self.rel_of(&final_path)?;
        if !file.metadata()?.is_file() {
            return Err(Refusal::NotAFile.into());
        }
        let mut bytes = Vec::new();
        file.take(most as u64).read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    /// [Root::read] with another size cap (`too_large` past it).
    pub fn read_up_to(&self, rel: &str, max: u64) -> Result<FileRead, ReadError> {
        let parts = check_rel(rel)?;
        self.check_dirs(&parts)?;
        let abs = self.join(&parts);
        let (file, final_path) = platform::open(&abs)?;
        let links = platform::links(&file)?;
        let rel = self.rel_of(&final_path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(Refusal::NotAFile.into());
        }
        if meta.len() > max {
            return Err(Refusal::TooLarge.into());
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        file.take(max + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max {
            return Err(Refusal::TooLarge.into());
        }
        Ok(FileRead {
            rel,
            size: bytes.len() as u64,
            bytes,
            mtime_ns: mtime_ns(&meta),
            links,
        })
    }
}

pub fn mtime_ns(meta: &std::fs::Metadata) -> i64 {
    match meta.modified().map(|t| t.duration_since(UNIX_EPOCH)) {
        Ok(Ok(d)) => d.as_nanos() as i64,
        Ok(Err(e)) => -(e.duration().as_nanos() as i64),
        Err(_) => 0,
    }
}

pub(crate) fn strip_verbatim(path: &Path) -> PathBuf {
    match path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

/// Cloud placeholders and reparse points, from attributes read without opening the file.
pub fn attribute_refusal(attributes: u32, reparse_tag: u32) -> Option<Refusal> {
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    const REPARSE_POINT: u32 = 0x400;
    if attributes & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0 {
        return Some(Refusal::Placeholder);
    }
    // shortcut: every reparse point is refused, not only symbolic links and mount points (tag `reparse_tag`);
    // revisit if deduplicated or other benign reparse files show up in real repositories.
    let _ = reparse_tag;
    if attributes & REPARSE_POINT != 0 {
        return Some(Refusal::ReparsePoint);
    }
    None
}

/// The attributes and reparse tag of a path's own directory entry, read without opening or following it; `None` when
/// it is missing (the probe of the data-location checks, docs/architecture.md §2).
pub(crate) fn probe_attributes(path: &Path) -> io::Result<Option<(u32, u32)>> {
    platform::attributes(path)
}

#[cfg(windows)]
pub(crate) use platform::{final_path, long_path, tag_info};

#[cfg(windows)]
mod platform {
    use super::{ReadError, Refusal, attribute_refusal};
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::{Component, Path, PathBuf, Prefix};
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, FileAttributeTagInfo, FindClose,
        FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindFirstFileNameW,
        FindNextFileNameW, GetFileInformationByHandle, GetFileInformationByHandleEx,
        GetFinalPathNameByHandleW, GetLongPathNameW, VOLUME_NAME_DOS, WIN32_FIND_DATAW,
    };

    const SHARE_ALL: u32 = 7; // read, write, delete

    fn wide_verbatim(path: &Path) -> Vec<u16> {
        let mut text = std::ffi::OsString::from(r"\\?\");
        text.push(path.as_os_str());
        text.encode_wide().chain(Some(0)).collect()
    }

    /// Attributes and reparse tag from the directory entry, without opening the file; `None` when it is missing.
    pub fn attributes(path: &Path) -> io::Result<Option<(u32, u32)>> {
        Ok(find(path)?.map(|d| (d.dwFileAttributes, d.dwReserved0)))
    }

    /// The entry's name as stored in its directory (its case, its long name), or `None` when it is missing or not
    /// valid UTF-16.
    pub fn entry_name(path: &Path) -> io::Result<Option<String>> {
        Ok(find(path)?.and_then(|d| {
            let n = d
                .cFileName
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(d.cFileName.len());
            String::from_utf16(&d.cFileName[..n]).ok()
        }))
    }

    /// The directory entry, read without opening the file (a link's own entry, not its target's).
    fn find(path: &Path) -> io::Result<Option<WIN32_FIND_DATAW>> {
        let name = wide_verbatim(path);
        let mut data = WIN32_FIND_DATAW::default();
        // SAFETY: `name` is NUL-terminated and `data` is a valid WIN32_FIND_DATAW for FindExInfoBasic.
        let handle = unsafe {
            FindFirstFileExW(
                name.as_ptr(),
                FindExInfoBasic,
                (&raw mut data).cast(),
                FindExSearchNameMatch,
                std::ptr::null(),
                0,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            let e = io::Error::last_os_error();
            return match e.raw_os_error().map(|c| c as u32) {
                Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => Ok(None),
                _ => Err(e),
            };
        }
        // SAFETY: `handle` came from FindFirstFileExW.
        unsafe { FindClose(handle) };
        Ok(Some(data))
    }

    pub(crate) fn final_path(file: &File) -> io::Result<PathBuf> {
        let handle = file.as_raw_handle();
        let mut buf = vec![0u16; 512];
        loop {
            // SAFETY: `buf` has `buf.len()` writable u16s; the handle is open.
            let n = unsafe {
                GetFinalPathNameByHandleW(
                    handle,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
                )
            } as usize;
            if n == 0 {
                return Err(io::Error::last_os_error());
            }
            if n < buf.len() {
                return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])));
            }
            buf.resize(n + 1, 0);
        }
    }

    /// Every name of the file (its hard links), as absolute paths; empty when they cannot be listed.
    pub fn names(path: &Path) -> Vec<PathBuf> {
        let drive = match path.components().next() {
            Some(Component::Prefix(p)) => match p.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d as char,
                _ => return vec![],
            },
            _ => return vec![],
        };
        let name = wide_verbatim(path);
        let mut out = Vec::new();
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        // SAFETY: `name` is NUL-terminated; `buf` holds `len` u16s.
        let h = unsafe { FindFirstFileNameW(name.as_ptr(), 0, &mut len, buf.as_mut_ptr()) };
        if h == INVALID_HANDLE_VALUE {
            return out;
        }
        loop {
            // the name is volume-relative ("\dir\file") and `len` counts its terminating NUL
            let s = String::from_utf16_lossy(&buf[..(len as usize).saturating_sub(1)]);
            out.push(PathBuf::from(format!("{drive}:{s}")));
            len = buf.len() as u32;
            // SAFETY: as above, with the search handle from FindFirstFileNameW.
            if unsafe { FindNextFileNameW(h, &mut len, buf.as_mut_ptr()) } == 0 {
                break;
            }
        }
        // SAFETY: `h` is an open search handle.
        unsafe { FindClose(h) };
        out
    }

    pub fn links(file: &File) -> io::Result<u32> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: `info` is a valid BY_HANDLE_FILE_INFORMATION; the handle is open.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.nNumberOfLinks)
    }

    pub(crate) fn long_path(path: &Path) -> io::Result<PathBuf> {
        let name = wide_verbatim(path);
        let mut buf = vec![0u16; 512];
        loop {
            // SAFETY: `name` is NUL-terminated and `buf` has `buf.len()` writable u16s.
            let n = unsafe { GetLongPathNameW(name.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) }
                as usize;
            if n == 0 {
                return Err(io::Error::last_os_error());
            }
            if n < buf.len() {
                return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])));
            }
            buf.resize(n + 1, 0);
        }
    }

    pub(crate) fn tag_info(file: &File) -> io::Result<(u32, u32)> {
        let mut info = FILE_ATTRIBUTE_TAG_INFO {
            FileAttributes: 0,
            ReparseTag: 0,
        };
        // SAFETY: `info` is a FILE_ATTRIBUTE_TAG_INFO of the size passed; the handle is open.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileAttributeTagInfo,
                (&raw mut info).cast(),
                size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((info.FileAttributes, info.ReparseTag))
    }

    /// Opens a file without following reparse points and returns it with its final path. Attributes are checked
    /// before the open (placeholders are never opened) and again on the handle; a reparse point anywhere on the path
    /// makes the final path differ from the long form of the requested path.
    pub fn open(path: &Path) -> Result<(File, PathBuf), ReadError> {
        let Some((attributes, tag)) = attributes(path)? else {
            return Err(Refusal::Missing.into());
        };
        if let Some(r) = attribute_refusal(attributes, tag) {
            return Err(r.into());
        }
        if attributes & 0x10 != 0 {
            return Err(Refusal::NotAFile.into());
        }
        let file = match OpenOptions::new()
            .read(true)
            .share_mode(SHARE_ALL)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(Refusal::Missing.into()),
            Err(e) => return Err(e.into()),
        };
        let (attributes, tag) = tag_info(&file)?;
        if let Some(r) = attribute_refusal(attributes, tag) {
            return Err(r.into());
        }
        let final_path = final_path(&file)?;
        let long = long_path(path)?;
        let same = |a: &Path, b: &Path| {
            super::fold_case(&super::strip_verbatim(a).to_string_lossy())
                == super::fold_case(&super::strip_verbatim(b).to_string_lossy())
        };
        if !same(&long, &final_path) {
            // the final path is checked against the root by the caller; a difference here is a link on the way
            if super::local_components(&final_path).is_ok() {
                return Err(Refusal::ReparsePoint.into());
            }
            return Err(Refusal::UncOrDevice.into());
        }
        Ok((file, final_path))
    }

    pub fn final_dir(dir: &Path) -> io::Result<PathBuf> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir)?;
        if !file.metadata()?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "root is not a directory",
            ));
        }
        final_path(&file)
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{ReadError, Refusal};
    use std::fs::File;
    use std::io;
    use std::path::{Path, PathBuf};

    pub fn attributes(path: &Path) -> io::Result<Option<(u32, u32)>> {
        match std::fs::symlink_metadata(path) {
            Ok(m) => Ok(Some((
                if m.file_type().is_symlink() {
                    0x400
                } else if m.is_dir() {
                    0x10
                } else {
                    0
                },
                0,
            ))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Refuses symbolic links on the path; the canonical path must equal the requested one.
    pub fn open(path: &Path) -> Result<(File, PathBuf), ReadError> {
        let meta = match std::fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(Refusal::Missing.into()),
            Err(e) => return Err(e.into()),
        };
        if meta.file_type().is_symlink() {
            return Err(Refusal::ReparsePoint.into());
        }
        let canonical = std::fs::canonicalize(path)?;
        if canonical != path {
            return Err(Refusal::ReparsePoint.into());
        }
        Ok((File::open(path)?, canonical))
    }

    pub fn final_dir(dir: &Path) -> io::Result<PathBuf> {
        std::fs::canonicalize(dir)
    }

    // shortcut: other hard-link names are not found off Windows (no API); a walk by inode would find them.
    pub fn names(_path: &Path) -> Vec<PathBuf> {
        vec![]
    }

    pub fn links(file: &File) -> io::Result<u32> {
        use std::os::unix::fs::MetadataExt;
        Ok(file.metadata()?.nlink() as u32)
    }

    pub fn entry_name(path: &Path) -> io::Result<Option<String>> {
        match std::fs::symlink_metadata(path) {
            Ok(_) => Ok(path
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
}
