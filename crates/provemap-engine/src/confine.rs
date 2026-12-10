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
    /// A control path component that resolves through an 8.3 alias to a differently named entry.
    ShortName,
    /// A verified read whose object, link count, parent or admission is not the one it expected.
    Unverified,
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
            Refusal::ShortName => "short_name",
            Refusal::Unverified => "unverified",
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

/// Review 100 (test-only): which native proof refused a verified read, and how.
#[cfg(all(test, windows))]
fn proof_failed(proof: &str, detail: impl FnOnce() -> String) {
    crate::index::absence::diag(|| format!("native proof failed: {proof}: {}", detail()));
}

impl From<Refusal> for ReadError {
    fn from(r: Refusal) -> Self {
        ReadError::Refused(r)
    }
}

/// What a verified read must find (revision 15, §2.3 of the stage-4 plan).
#[derive(Clone, Copy)]
#[allow(dead_code)] // Constructed from stage 4 on.
pub(crate) enum Expected<'a> {
    /// The content or target guard: the reported object, with ordinary admission of its actual path, decided by
    /// `admit` from the caller's already-built rules.
    Native {
        id: crate::store::native::NativeId,
        parent_id: Option<[u8; 16]>,
        kind: crate::store::native::Kind,
        admit: &'a dyn Fn(&str) -> bool,
    },
    /// A control read of a fixed logical path, with no Rules admission and no witness.
    Control(&'a str),
}

#[cfg(test)]
type Hook = Box<dyn FnOnce()>;

#[cfg(test)]
std::thread_local! {
    /// Runs between a verified read's name precheck and its open (S-R).
    pub(crate) static BEFORE_VERIFIED_OPEN: std::cell::Cell<Option<Hook>> = const { std::cell::Cell::new(None) };
    /// Runs between a verified read's byte read and its recheck (S-R).
    pub(crate) static AFTER_VERIFIED_READ: std::cell::Cell<Option<Hook>> = const { std::cell::Cell::new(None) };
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
    /// The identity of the object the bytes were read from, taken on the reading handle (Windows; §2.4).
    pub(crate) witness: Option<crate::store::native::NativeId>,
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
fn local_components(path: &Path) -> Result<Vec<String>, Refusal> {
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

    /// Whether an absolute path names the root itself, compared component by component under the case fold.
    pub(crate) fn is_root(&self, abs: &Path) -> bool {
        local_components(abs).is_ok_and(|comps| {
            comps.len() == self.folded.len()
                && comps
                    .iter()
                    .zip(&self.folded)
                    .all(|(a, b)| fold_case(a) == *b)
        })
    }

    /// The root-relative path of an absolute path, after the syntax rules; refuses paths outside the root.
    pub fn rel_of(&self, abs: &Path) -> Result<String, Refusal> {
        let comps = local_components(abs)?;
        let n = self.folded.len();
        if comps.len() <= n
            || comps[..n]
                .iter()
                .zip(&self.folded)
                .any(|(a, b)| fold_case(a) != *b)
        {
            return Err(Refusal::OutsideRoot);
        }
        let rest = &comps[n..];
        for c in rest {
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
        #[cfg(test)]
        crate::watch::trace::control_observed("marker");
        let Some((attributes, tag)) = self.attributes(rel)? else {
            return Ok(false);
        };
        if attribute_refusal(attributes, tag).is_some() {
            return Ok(true);
        }
        // Bound to the marker's own entry (an alias on the way is `short_name`); a file marker clashes with an
        // exclusive writer even when the directory entry is visible.
        let checked = if attributes & DIRECTORY != 0 {
            self.control_dir(rel)
        } else {
            self.read_control(rel, 0).map(drop)
        };
        match checked {
            Ok(()) | Err(ReadError::Refused(Refusal::TooLarge)) => Ok(true),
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
        self.read_up_to(rel, MAX_FILE)
    }

    /// The verified read of revision 15 (S-V). The Control form is [Root::read_control] of the logical path, with no
    /// admission and no witness. The Native form opens `rel` as a metadata handle, proves on that handle that the
    /// object is the expected one (final path in the root, attributes, type, volume, file ID, one live link, the parent
    /// when given) and that its actual path is admitted, reads through `ReOpenFile` on it and checks the same object
    /// again after the read; any mismatch is `unverified` (or the attribute refusal) with no bytes. It returns the
    /// witnessed identity. Off Windows the Native form is [Root::read], with no witness.
    pub(crate) fn read_verified(
        &self,
        rel: &str,
        expected: &Expected<'_>,
    ) -> Result<(FileRead, Option<crate::store::native::NativeId>), ReadError> {
        match *expected {
            Expected::Control(logical) => self
                .read_control(logical, MAX_FILE)
                .map(|read| (read, None)),
            Expected::Native {
                id,
                parent_id,
                kind,
                admit,
            } => self.read_native(rel, id, parent_id, kind, admit),
        }
    }

    /// The metadata-first half of the native read: `rel` opened as a metadata handle, the object on that handle proved
    /// to be the expected one ([Root::check_native]) and its actual path admitted. Returns the handle and that path.
    #[cfg(windows)]
    fn open_native(
        &self,
        rel: &str,
        id: crate::store::native::NativeId,
        parent_id: Option<[u8; 16]>,
        kind: crate::store::native::Kind,
        admit: &dyn Fn(&str) -> bool,
    ) -> Result<(std::fs::File, String), ReadError> {
        let parts = check_rel(rel)?;
        self.check_dirs(&parts)?;
        #[cfg(test)]
        if let Some(hook) = BEFORE_VERIFIED_OPEN.take() {
            hook();
        }
        let file = platform::open_metadata(&self.join(&parts))?;
        let actual = self.check_native(&file, id, parent_id, kind)?;
        if !admit(&actual) {
            #[cfg(test)]
            proof_failed("admission", || format!("actual path {actual} for {rel}"));
            return Err(Refusal::Unverified.into());
        }
        Ok((file, actual))
    }

    /// Whether `rel` currently names the recorded object, for classification only: the canonical actual path, or the
    /// refusal. The handle is dropped; a later byte read of the object proves everything again on its own handle.
    #[cfg(windows)]
    pub(crate) fn verify_native(
        &self,
        rel: &str,
        id: crate::store::native::NativeId,
        parent_id: Option<[u8; 16]>,
        kind: crate::store::native::Kind,
    ) -> Result<String, ReadError> {
        self.open_native(rel, id, parent_id, kind, &|_| true)
            .map(|(_, actual)| actual)
    }

    #[cfg(not(windows))]
    pub(crate) fn verify_native(
        &self,
        _: &str,
        _: crate::store::native::NativeId,
        _: Option<[u8; 16]>,
        _: crate::store::native::Kind,
    ) -> Result<String, ReadError> {
        Err(Refusal::Unverified.into())
    }

    #[cfg(windows)]
    fn read_native(
        &self,
        rel: &str,
        id: crate::store::native::NativeId,
        parent_id: Option<[u8; 16]>,
        kind: crate::store::native::Kind,
        admit: &dyn Fn(&str) -> bool,
    ) -> Result<(FileRead, Option<crate::store::native::NativeId>), ReadError> {
        let (file, actual) = self.open_native(rel, id, parent_id, kind, admit)?;
        // A directory is verified for classification only; it has no bytes.
        if kind == crate::store::native::Kind::Dir {
            #[cfg(test)]
            proof_failed("kind", || {
                format!("{rel} is a directory duty, which has no bytes")
            });
            return Err(Refusal::Unverified.into());
        }
        let reader = platform::reopen_read(&file)?;
        let meta = reader.metadata()?;
        if meta.len() > MAX_FILE {
            return Err(Refusal::TooLarge.into());
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        // Counted where the bytes are read, so a read refused after it still shows (review 65 C-B4).
        #[cfg(test)]
        crate::watch::trace::byte_read(&actual, true);
        reader.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_FILE {
            return Err(Refusal::TooLarge.into());
        }
        #[cfg(test)]
        if let Some(hook) = AFTER_VERIFIED_READ.take() {
            hook();
        }
        let again = self.check_native(&file, id, parent_id, kind)?;
        if crate::index::path_identity(&again) != crate::index::path_identity(&actual) {
            #[cfg(test)]
            proof_failed("path after read", || format!("{actual} became {again}"));
            return Err(Refusal::Unverified.into());
        }
        let read = FileRead {
            rel: actual,
            size: bytes.len() as u64,
            bytes,
            mtime_ns: mtime_ns(&meta),
            links: 1,
            witness: Some(id),
        };
        Ok((read, Some(id)))
    }

    /// On the opened handle: no reparse point or placeholder, the expected kind (a directory for `Kind::Dir`, else a
    /// file with one live link), inside the root, the expected volume and file ID and, when given, the expected parent.
    /// Returns the object's canonical root-relative path.
    #[cfg(windows)]
    fn check_native(
        &self,
        file: &std::fs::File,
        id: crate::store::native::NativeId,
        parent_id: Option<[u8; 16]>,
        kind: crate::store::native::Kind,
    ) -> Result<String, ReadError> {
        const DIRECTORY: u32 = 0x10;
        let (final_path, attributes, tag) = platform::handle_state(file)?;
        if let Some(r) = attribute_refusal(attributes, tag) {
            return Err(r.into());
        }
        let dir = kind == crate::store::native::Kind::Dir;
        if attributes & DIRECTORY != 0 && !dir {
            return Err(Refusal::NotAFile.into());
        }
        if attributes & DIRECTORY == 0 && dir {
            #[cfg(test)]
            proof_failed("kind", || "a directory duty found a file".into());
            return Err(Refusal::Unverified.into());
        }
        let actual = self.rel_of(&final_path)?;
        let info = crate::watch::file_id_info(file)?;
        let parent = match parent_id {
            None => true,
            Some(want) => {
                let Some(dir) = final_path.parent() else {
                    #[cfg(test)]
                    proof_failed("parent", || format!("{actual} has no parent directory"));
                    return Err(Refusal::Unverified.into());
                };
                crate::watch::file_id_info(&platform::open_metadata(dir)?)?
                    .FileId
                    .Identifier
                    == want
            }
        };
        // The proofs in their original order; the link count is read only when volume and ID hold, as before.
        let volume = info.VolumeSerialNumber.to_le_bytes() == id.volume;
        let file_id = info.FileId.Identifier == id.file_id;
        let links = if volume && file_id && !dir {
            Some(platform::links(file)?)
        } else {
            None
        };
        if !volume || !file_id || links.is_some_and(|n| n != 1) || !parent {
            #[cfg(test)]
            proof_failed("identity", || {
                let links = match links {
                    Some(n) => n.to_string(),
                    None if dir => "not applicable (directory)".into(),
                    None => "not evaluated".into(),
                };
                format!(
                    "{actual}: volume {volume}, file ID {file_id}, links {links}, parent {parent}"
                )
            });
            return Err(Refusal::Unverified.into());
        }
        Ok(actual)
    }

    #[cfg(not(windows))]
    fn read_native(
        &self,
        rel: &str,
        _: crate::store::native::NativeId,
        _: Option<[u8; 16]>,
        _: crate::store::native::Kind,
        _: &dyn Fn(&str) -> bool,
    ) -> Result<(FileRead, Option<crate::store::native::NativeId>), ReadError> {
        self.read(rel).map(|read| (read, None))
    }

    /// The entry `rel` names when its last component is an 8.3 alias of a differently named entry: `short_name`.
    pub(crate) fn short_name_refusal(&self, rel: &str) -> Option<Refusal> {
        let parts = check_rel(rel).ok()?;
        let (name, ..) = platform::entry(&self.join(&parts)).ok()??;
        (fold_case(&name) != fold_case(parts[parts.len() - 1])).then_some(Refusal::ShortName)
    }

    /// The precheck of a control path (architecture §3): from the root down, each component's own directory entry must
    /// exist, carry the requested name (an 8.3 alias of another entry is `short_name`), be no reparse point or
    /// placeholder, and be a directory unless it is the leaf. One directory-entry lookup per component, as
    /// [Root::check_dirs] does; nothing behind a link is looked up.
    fn check_control(&self, parts: &[&str]) -> Result<(), ReadError> {
        const DIRECTORY: u32 = 0x10;
        for (i, part) in parts.iter().enumerate() {
            let Some((name, attributes, tag)) = platform::entry(&self.join(&parts[..=i]))? else {
                return Err(Refusal::Missing.into());
            };
            if fold_case(&name) != fold_case(part) {
                return Err(Refusal::ShortName.into());
            }
            if let Some(r) = attribute_refusal(attributes, tag) {
                return Err(r.into());
            }
            if i + 1 < parts.len() && attributes & DIRECTORY == 0 {
                return Err(Refusal::Missing.into());
            }
        }
        Ok(())
    }

    /// Opens the control entry `rel` as a metadata handle (no data access) after the precheck, and proves the opened
    /// object is the one the logical path names ([Root::check_bound]).
    fn control_handle(&self, rel: &str, dir: bool) -> Result<std::fs::File, ReadError> {
        let parts = check_rel(rel)?;
        self.check_control(&parts)?;
        #[cfg(test)]
        if let Some(hook) = BEFORE_VERIFIED_OPEN.take() {
            hook();
        }
        let file = platform::open_metadata(&self.join(&parts))?;
        self.check_bound(&file, rel, dir)?;
        Ok(file)
    }

    /// The opened object's final path, as a root-relative path, equals the logical path `rel` component for component
    /// (case-only spellings equal; an alias of any component is `short_name`), and its attributes show no reparse
    /// point or placeholder and the expected type. Returns that canonical path.
    #[cfg(windows)]
    fn check_bound(&self, file: &std::fs::File, rel: &str, dir: bool) -> Result<String, ReadError> {
        const DIRECTORY: u32 = 0x10;
        let (final_path, attributes, tag) = platform::handle_state(file)?;
        if let Some(r) = attribute_refusal(attributes, tag) {
            return Err(r.into());
        }
        let actual = self.rel_of(&final_path)?;
        if crate::index::path_identity(&actual) != crate::index::path_identity(rel) {
            return Err(Refusal::ShortName.into());
        }
        match (attributes & DIRECTORY != 0, dir) {
            (true, false) => Err(Refusal::NotAFile.into()),
            (false, true) => Err(Refusal::Missing.into()),
            _ => Ok(actual),
        }
    }

    // shortcut: off Windows there are no 8.3 aliases and the object is not re-identified on its handle; bind to the
    // inode if another platform becomes supported.
    #[cfg(not(windows))]
    fn check_bound(&self, file: &std::fs::File, rel: &str, dir: bool) -> Result<String, ReadError> {
        match (file.metadata()?.is_dir(), dir) {
            (true, false) => Err(Refusal::NotAFile.into()),
            (false, true) => Err(Refusal::Missing.into()),
            _ => Ok(rel.to_string()),
        }
    }

    /// A control directory (`.git/info`, a nested `.git` marker directory) bound to its logical path; no bytes are read.
    pub(crate) fn control_dir(&self, rel: &str) -> Result<(), ReadError> {
        self.control_handle(rel, true).map(drop)
    }

    /// A control read (`.git/HEAD`, `.git/info/exclude`, a `.gitignore`, a nested `.git` file): never subject to
    /// ignore admission, and bound to the logical path `rel`. After the precheck the leaf is opened as a metadata
    /// handle whose final path must be `rel`; the bytes are read through `ReOpenFile` on that handle, and the same
    /// object's final path and attributes are checked again after the read, so a namespace change before the open is
    /// refused (`short_name`) and one after it either leaves the object bound or refuses the bytes.
    pub(crate) fn read_control(&self, rel: &str, max: u64) -> Result<FileRead, ReadError> {
        let file = self.control_handle(rel, false)?;
        let links = platform::links(&file)?;
        let reader = platform::reopen_read(&file)?;
        let meta = reader.metadata()?;
        if meta.len() > max {
            return Err(Refusal::TooLarge.into());
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        #[cfg(test)]
        crate::watch::trace::byte_read(rel, true);
        reader.take(max + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max {
            return Err(Refusal::TooLarge.into());
        }
        #[cfg(test)]
        if let Some(hook) = AFTER_VERIFIED_READ.take() {
            hook();
        }
        let rel = self.check_bound(&file, rel, false)?;
        Ok(FileRead {
            rel,
            size: bytes.len() as u64,
            bytes,
            mtime_ns: mtime_ns(&meta),
            links,
            witness: None,
        })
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
        #[cfg(test)]
        crate::watch::trace::byte_read(&rel, false);
        (&file).take(max + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max {
            return Err(Refusal::TooLarge.into());
        }
        Ok(FileRead {
            rel,
            size: bytes.len() as u64,
            bytes,
            mtime_ns: mtime_ns(&meta),
            links,
            witness: platform::witness(&file),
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

fn strip_verbatim(path: &Path) -> PathBuf {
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

/// The final path of an open handle (`GetFinalPathNameByHandleW`, normalized, DOS volume name).
#[cfg(windows)]
pub(crate) fn final_path(file: &std::fs::File) -> io::Result<PathBuf> {
    platform::final_path(file)
}

#[cfg(windows)]
mod platform {
    use super::{ReadError, Refusal, attribute_refusal};
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::io::FromRawHandle;
    use std::path::{Component, Path, PathBuf, Prefix};
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GENERIC_READ, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, FileAttributeTagInfo, FindClose,
        FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindFirstFileNameW,
        FindNextFileNameW, GetFileInformationByHandle, GetFileInformationByHandleEx,
        GetFinalPathNameByHandleW, GetLongPathNameW, ReOpenFile, VOLUME_NAME_DOS, WIN32_FIND_DATAW,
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

    /// The entry's stored name with its attributes and reparse tag, read without opening it; `None` when it is missing.
    /// A name that is not valid UTF-16 is returned lossily, so it never equals a requested component it does not spell.
    pub fn entry(path: &Path) -> io::Result<Option<(String, u32, u32)>> {
        Ok(find(path)?.map(|d| {
            let n = d
                .cFileName
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(d.cFileName.len());
            (
                String::from_utf16_lossy(&d.cFileName[..n]),
                d.dwFileAttributes,
                d.dwReserved0,
            )
        }))
    }

    /// Opens an entry for its metadata only (no data access, so no share-mode clash and no recall), without following
    /// a reparse point; a directory opens too.
    pub fn open_metadata(path: &Path) -> Result<File, ReadError> {
        const FILE_READ_ATTRIBUTES: u32 = 0x80;
        match OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(SHARE_ALL)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
        {
            Ok(f) => Ok(f),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(Refusal::Missing.into()),
            Err(e) => Err(e.into()),
        }
    }

    /// The open object's final path with its attributes and reparse tag, read on the handle.
    pub fn handle_state(file: &File) -> io::Result<(PathBuf, u32, u32)> {
        let (attributes, tag) = tag_info(file)?;
        Ok((final_path(file)?, attributes, tag))
    }

    /// A data handle on the same object as `file` (`ReOpenFile`), never a new name lookup.
    pub fn reopen_read(file: &File) -> io::Result<File> {
        // SAFETY: the handle is open; ReOpenFile returns a new handle or INVALID_HANDLE_VALUE.
        let handle = unsafe { ReOpenFile(file.as_raw_handle(), GENERIC_READ, SHARE_ALL, 0) };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `handle` is a new, owned, open file handle.
        Ok(unsafe { File::from_raw_handle(handle) })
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

    pub fn final_path(file: &File) -> io::Result<PathBuf> {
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

    /// The identity of the object behind the reading handle; `None` when it cannot be read.
    pub fn witness(file: &File) -> Option<crate::store::native::NativeId> {
        let info = crate::watch::file_id_info(file).ok()?;
        Some(crate::store::native::NativeId {
            volume: info.VolumeSerialNumber.to_le_bytes(),
            file_id: info.FileId.Identifier,
        })
    }

    pub fn links(file: &File) -> io::Result<u32> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: `info` is a valid BY_HANDLE_FILE_INFORMATION; the handle is open.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.nNumberOfLinks)
    }

    fn long_path(path: &Path) -> io::Result<PathBuf> {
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

    fn tag_info(file: &File) -> io::Result<(u32, u32)> {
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

    pub fn entry(path: &Path) -> io::Result<Option<(String, u32, u32)>> {
        let Some((attributes, tag)) = attributes(path)? else {
            return Ok(None);
        };
        Ok(entry_name(path)?.map(|name| (name, attributes, tag)))
    }

    pub fn open_metadata(path: &Path) -> Result<File, ReadError> {
        if std::fs::metadata(path).is_ok_and(|m| m.is_dir()) {
            return Ok(File::open(path)?);
        }
        Ok(open(path)?.0)
    }

    pub fn reopen_read(file: &File) -> io::Result<File> {
        file.try_clone()
    }

    pub fn witness(_: &File) -> Option<crate::store::native::NativeId> {
        None
    }
}

#[cfg(all(test, windows))]
mod revision15_tests {
    use super::{Expected, ReadError, Root};
    use crate::store::native::{Kind, NativeId};
    use crate::test_fixtures::{evidence, set_short_name, temp_fixture};
    use std::cell::Cell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    fn native_id(path: &Path) -> NativeId {
        let info =
            crate::watch::file_id_info(&crate::watch::open_for_identity(path).unwrap()).unwrap();
        NativeId {
            volume: info.VolumeSerialNumber.to_le_bytes(),
            file_id: info.FileId.Identifier,
        }
    }

    fn admit_all(_: &str) -> bool {
        true
    }

    fn native(id: NativeId) -> Expected<'static> {
        Expected::Native {
            id,
            parent_id: None,
            kind: Kind::File,
            admit: &admit_all,
        }
    }

    fn fixture(name: &str) -> (PathBuf, PathBuf) {
        let base = temp_fixture(name);
        let root = base.join("root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.toy"), "def a\n").unwrap();
        std::fs::write(root.join("b.toy"), "def b\n").unwrap();
        (base, root)
    }

    fn swap(root: &Path) {
        std::fs::rename(root.join("a.toy"), root.join("swap.tmp")).unwrap();
        std::fs::rename(root.join("b.toy"), root.join("a.toy")).unwrap();
        std::fs::rename(root.join("swap.tmp"), root.join("b.toy")).unwrap();
    }

    fn outcome(read: &Result<(super::FileRead, Option<NativeId>), ReadError>) -> String {
        match read {
            Ok((file, id)) => format!(
                "ok {:?} {:?} {id:?}",
                file.rel,
                String::from_utf8_lossy(&file.bytes)
            ),
            Err(error) => format!("err {error:?}"),
        }
    }

    /// R2: the verified read binds bytes to the object it was asked for. With A pinned by an open handle and the
    /// names of A and B swapped, a read expecting A's identity at A's old name returns no bytes, and a read expecting
    /// B's identity there returns B's bytes with B's witness.
    #[test]
    fn revision15_native_handles_separate_a_and_b_while_pinned() {
        let (base, root) = fixture("verified-pinned");
        let (a, b) = (
            native_id(&root.join("a.toy")),
            native_id(&root.join("b.toy")),
        );
        let pinned = std::fs::File::open(root.join("a.toy")).unwrap();
        swap(&root);
        let r = Root::new(&root).unwrap();
        let as_a = r.read_verified("a.toy", &native(a));
        let as_b = r.read_verified("a.toy", &native(b));
        drop(pinned);
        let report = format!(
            "A {a:?} B {b:?}\nas A: {}\nas B: {}\n",
            outcome(&as_a),
            outcome(&as_b)
        );
        evidence(&base, &report);
        assert!(as_a.is_err(), "B's bytes were admitted as A: {report}");
        let (file, witness) = as_b.unwrap_or_else(|e| panic!("B was refused: {e:?}\n{report}"));
        assert_eq!(file.bytes, b"def b\n", "{report}");
        assert_eq!(witness, Some(b), "{report}");
        drop(r);
        std::fs::remove_dir_all(&base).unwrap();
    }

    fn set_attributes(path: &Path, add: u32) {
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::fs::MetadataExt;
        let attributes = std::fs::metadata(path).unwrap().file_attributes() | add;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: wide is NUL-terminated.
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(wide.as_ptr(), attributes)
        };
        assert_ne!(
            ok,
            0,
            "SetFileAttributesW({path:?}): {}",
            std::io::Error::last_os_error()
        );
    }

    /// R2: a namespace swap or an attribute change between the byte read and its recheck admits no bytes.
    #[test]
    fn revision15_swap_or_attribute_change_during_read_admits_no_bytes() {
        let mut report = String::new();
        let mut admitted = vec![];
        for case in ["swap", "offline"] {
            let (base, root) = fixture(&format!("verified-{case}"));
            let a = native_id(&root.join("a.toy"));
            let ran = Rc::new(Cell::new(false));
            let hook = {
                let (root, ran) = (root.clone(), ran.clone());
                Box::new(move || {
                    ran.set(true);
                    if case == "swap" {
                        swap(&root);
                    } else {
                        set_attributes(&root.join("a.toy"), 0x1000);
                    }
                })
            };
            super::AFTER_VERIFIED_READ.set(Some(hook));
            let r = Root::new(&root).unwrap();
            let read = r.read_verified("a.toy", &native(a));
            let _ = super::AFTER_VERIFIED_READ.take();
            report += &format!("{case}: hook ran {}, {}\n", ran.get(), outcome(&read));
            evidence(&base, &report);
            drop(r);
            if !ran.get() || read.is_ok() {
                admitted.push(case);
            } else {
                std::fs::remove_dir_all(&base).unwrap();
            }
        }
        assert!(
            admitted.is_empty(),
            "bytes admitted across a change: {admitted:?}\n{report}"
        );
    }

    fn head_of(r: &Root, data: &Path) -> Result<Option<String>, ReadError> {
        crate::index::Indexer::new(
            r.clone(),
            crate::store::Writer::open(data).unwrap().unwrap(),
            crate::toy::Toy,
        )
        .head()
    }

    /// Review 57 B2: a control entry renamed away between the name precheck and the open, with its spelling assigned
    /// as the short name of another in-root entry, yields the `short_name` refusal and no byte read of the substitute
    /// (S-R), for HEAD, the `.git/info` directory of the exclude file and the directory of a `.gitignore`.
    #[test]
    fn revision15_control_namespace_change_between_precheck_and_open_reads_no_bytes() {
        use crate::discover::{Admission, Rules};
        let base = temp_fixture("control-namespace-change");
        let mut report = String::new();
        let mut failures = vec![];
        let counters = std::sync::Arc::new(crate::watch::trace::Counters::default());
        crate::watch::trace::install_counters(counters.clone());
        let reads = || -> Vec<String> {
            counters
                .reads
                .lock()
                .unwrap()
                .drain(..)
                .map(|(rel, _, _)| rel)
                .collect()
        };
        let substitute = |root: &Path,
                          from: &'static str,
                          away: &'static str,
                          other: &'static str,
                          short: &'static str| {
            let ran = Rc::new(Cell::new(false));
            let (root, flag) = (root.to_path_buf(), ran.clone());
            super::BEFORE_VERIFIED_OPEN.set(Some(Box::new(move || {
                flag.set(true);
                std::fs::rename(root.join(from), root.join(away)).unwrap();
                set_short_name(&root.join(other), short);
            })));
            ran
        };

        // HEAD
        let root = base.join("head").join("root");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(
            root.join(".git/substitute-longname"),
            "ref: refs/heads/evil\n",
        )
        .unwrap();
        let r = Root::new(&root).unwrap();
        let ran = substitute(
            &root,
            ".git/HEAD",
            ".git/head-moved-away",
            ".git/substitute-longname",
            "HEAD",
        );
        let head = head_of(&r, &base.join("head").join("data"));
        let _ = super::BEFORE_VERIFIED_OPEN.take();
        let seen = reads();
        report += &format!("head: ran {} {head:?} reads {seen:?}\n", ran.get());
        if !ran.get()
            || seen.iter().any(|rel| rel.contains("substitute"))
            || !matches!(&head, Err(ReadError::Refused(reason)) if reason.as_str() == "short_name")
        {
            failures.push("head");
        }

        // .git/info/exclude
        let root = base.join("info").join("root");
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::create_dir_all(root.join(".git/substitute-longdir")).unwrap();
        std::fs::write(root.join(".git/info/exclude"), "kept.toy\n").unwrap();
        std::fs::write(root.join(".git/substitute-longdir/exclude"), "x.toy\n").unwrap();
        std::fs::write(root.join("x.toy"), "def x\n").unwrap();
        let r = Root::new(&root).unwrap();
        let ran = substitute(
            &root,
            ".git/info",
            ".git/info-moved-away",
            ".git/substitute-longdir",
            "INFO",
        );
        let mut rules = Rules::new(&r);
        let _ = super::BEFORE_VERIFIED_OPEN.take();
        let text = rules.exclude_text().map(|t| t.map(str::to_owned));
        let admitted = rules.admit("x.toy");
        let seen = reads();
        report += &format!(
            "info: ran {} {text:?} {admitted:?} reads {seen:?}\n",
            ran.get()
        );
        if !ran.get()
            || seen.iter().any(|rel| rel.contains("substitute"))
            || text != Some(None)
            || admitted == Admission::Ignored
        {
            failures.push("info");
        }

        // sub/.gitignore
        let root = base.join("gitignore").join("root");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(root.join("substitute-longdir")).unwrap();
        std::fs::write(root.join("sub/.gitignore"), "kept.toy\n").unwrap();
        std::fs::write(root.join("sub/x.toy"), "def x\n").unwrap();
        std::fs::write(root.join("substitute-longdir/.gitignore"), "x.toy\n").unwrap();
        std::fs::write(root.join("substitute-longdir/x.toy"), "def x\n").unwrap();
        let r = Root::new(&root).unwrap();
        let ran = substitute(&root, "sub", "sub-moved-away", "substitute-longdir", "SUB");
        let admitted = Rules::new(&r).admit("sub/x.toy");
        let _ = super::BEFORE_VERIFIED_OPEN.take();
        let seen = reads();
        report += &format!("gitignore: ran {} {admitted:?} reads {seen:?}\n", ran.get());
        if !ran.get()
            || seen.iter().any(|rel| rel.contains("substitute"))
            || admitted == Admission::Ignored
        {
            failures.push("gitignore");
        }

        evidence(&base, &report);
        println!("{report}");
        assert!(
            failures.is_empty(),
            "control read through a substituted entry: {failures:?}\n{report}"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Review 65 C-B4: the byte-read counter (S-R) records every data read where it happens, so a read refused after
    /// its bytes were read still appears; an empty counter is then evidence that no bytes were read.
    #[test]
    fn revision15_byte_read_counter_records_reads_refused_after_the_read() {
        let mut report = String::new();
        let mut failures = vec![];
        for case in ["verified", "control"] {
            let (base, root) = fixture(&format!("counter-{case}"));
            std::fs::create_dir_all(root.join(".git")).unwrap();
            std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
            let counters = std::sync::Arc::new(crate::watch::trace::Counters::default());
            crate::watch::trace::install_counters(counters.clone());
            let ran = Rc::new(Cell::new(false));
            let hook = {
                let (root, ran) = (root.clone(), ran.clone());
                Box::new(move || {
                    ran.set(true);
                    if case == "verified" {
                        swap(&root);
                    } else {
                        std::fs::rename(root.join(".git/HEAD"), root.join(".git/head-moved-away"))
                            .unwrap();
                    }
                })
            };
            let r = Root::new(&root).unwrap();
            super::AFTER_VERIFIED_READ.set(Some(hook));
            let (refused, path) = if case == "verified" {
                let a = native_id(&root.join("a.toy"));
                let read = r.read_verified("a.toy", &native(a));
                report += &format!("{case}: {}\n", outcome(&read));
                (matches!(read, Err(ReadError::Refused(_))), "a.toy")
            } else {
                let read = r.read_control(".git/HEAD", 1024);
                report += &format!("{case}: {:?}\n", read.as_ref().map(|f| &f.rel));
                (matches!(read, Err(ReadError::Refused(_))), ".git/HEAD")
            };
            let _ = super::AFTER_VERIFIED_READ.take();
            let reads: Vec<String> = counters
                .reads
                .lock()
                .unwrap()
                .iter()
                .map(|(rel, _, _)| rel.clone())
                .collect();
            report += &format!("{case}: hook ran {}, reads {reads:?}\n", ran.get());
            evidence(&base, &report);
            drop(r);
            if !ran.get() || !refused || reads != [path] {
                failures.push(case);
            } else {
                std::fs::remove_dir_all(&base).unwrap();
            }
        }
        assert!(
            failures.is_empty(),
            "a read refused after its bytes left no counter entry: {failures:?}\n{report}"
        );
    }
}
