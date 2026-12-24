//! The product's placement of the data directory (docs/architecture.md §2; spec B10(a), (c)). Windows only; elsewhere
//! every call refuses.
//!
//! Order for an admission attempt: form of the path → top-down probe of every existing component (`attribute_refusal`:
//! every reparse tag and placeholder) → pin the deepest existing directory E → the same probe again on the pinned chain →
//! relation to the root → git relation → creation relative to the pin, one component at a time → admission of the engine
//! directory under its pin. The first create is after every check; nothing created is found again by path before it is
//! pinned (see [`crate::pin`]). A sharing violation anywhere means a creator holds a new directory exclusively: the whole
//! attempt is repeated until one deadline, then it refuses with `init_incomplete`.

use crate::confine::{ReadError, Refusal, Root};
#[cfg(windows)]
use crate::confine::{attribute_refusal, local_components, probe_attributes};
use crate::data_dir::{Admitted, Hooks, Placement, PlacementError, Reason};
#[cfg(windows)]
use crate::data_dir::{
    ENGINE_FILES, IGNORE_BYTES, IGNORE_FILE, Kind, OWNER_RECORD, Point, data_dir, overlaps,
    owner_record, repo_id,
};
use crate::git_index::MAX_INDEX_BYTES;
#[cfg(windows)]
use crate::git_index::first_component_tracked;
#[cfg(windows)]
use crate::pin::{CreateError, Pin, PinError};
#[cfg(windows)]
#[cfg(windows)]
use std::io::{self, Write};
#[cfg(windows)]
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::time::Instant;

#[cfg(not(windows))]
pub(crate) fn admit(
    _root: &Root,
    _placement: &Placement,
    _engine_id: &str,
    _write: bool,
    _hooks: &Hooks<'_>,
) -> Result<Admitted, PlacementError> {
    Err(refuse(
        Reason::Undecidable,
        "data placement is implemented for Windows only".into(),
    ))
}

fn refuse(reason: Reason, message: String) -> PlacementError {
    PlacementError::Refused { reason, message }
}

/// How an attempt ended without an admission.
#[cfg(windows)]
enum Step {
    /// A creator holds a directory exclusively: wait and run the attempt again.
    Busy,
    Fail(PlacementError),
}

#[cfg(windows)]
impl From<PlacementError> for Step {
    fn from(e: PlacementError) -> Self {
        Step::Fail(e)
    }
}

#[cfg(windows)]
impl From<io::Error> for Step {
    fn from(e: io::Error) -> Self {
        Step::Fail(PlacementError::Io(e))
    }
}

#[cfg(windows)]
pub(crate) fn admit(
    root: &Root,
    placement: &Placement,
    engine_id: &str,
    write: bool,
    hooks: &Hooks<'_>,
) -> Result<Admitted, PlacementError> {
    match placement {
        Placement::External { base } => admit_external(root, base, engine_id, write, hooks),
        Placement::InRepository => admit_in_repository(root, engine_id, write, hooks),
    }
}

#[cfg(windows)]
fn admit_external(
    root: &Root,
    base: &Path,
    engine_id: &str,
    write: bool,
    hooks: &Hooks<'_>,
) -> Result<Admitted, PlacementError> {
    // a drive-relative (`D:x`), rooted (`\x`) or plain relative base names a place that depends on process state:
    // refused before anything is probed or opened
    if !base.is_absolute() {
        return Err(refuse(
            Reason::Undecidable,
            format!(
                "the base {:?} is not an absolute path",
                base.display().to_string()
            ),
        ));
    }
    let root_text = root.path().to_string_lossy().into_owned();
    let dir = data_dir(base, &root_text, engine_id);
    let record = owner_record(&repo_id(&root_text), engine_id);
    retrying(hooks, &dir, || attempt(root, &dir, &record, write, hooks))
}

/// Runs an attempt again while a creator holds a directory, under one deadline for the whole admission.
#[cfg(windows)]
fn retrying(
    hooks: &Hooks<'_>,
    dir: &Path,
    mut attempt: impl FnMut() -> Result<Admitted, Step>,
) -> Result<Admitted, PlacementError> {
    let deadline = Instant::now() + hooks.window;
    loop {
        match attempt() {
            Ok(admitted) => return Ok(admitted),
            Err(Step::Fail(e)) => return Err(e),
            Err(Step::Busy) if Instant::now() >= deadline => {
                return Err(refuse(
                    Reason::InitIncomplete,
                    format!(
                        "another process is still creating a directory under {:?}; try again",
                        dir.display().to_string()
                    ),
                ));
            }
            Err(Step::Busy) => std::thread::sleep(crate::settings::poll()),
        }
    }
}

#[cfg(windows)]
fn undecidable(message: impl Into<String>) -> Step {
    Step::Fail(refuse(Reason::Undecidable, message.into()))
}

#[cfg(windows)]
fn probe(hooks: &Hooks<'_>, path: &Path) -> io::Result<Option<(u32, u32)>> {
    match (hooks.probe)(path) {
        Some(answer) => answer,
        None => probe_attributes(path),
    }
}

/// Probes the existing prefixes top-down: the number that exist. Each existing one must be a directory and pass
/// `attribute_refusal` (every reparse tag and cloud placeholder refuses); any error but "missing" is no decision.
#[cfg(windows)]
fn existing_prefixes(prefixes: &[PathBuf], hooks: &Hooks<'_>) -> Result<usize, Step> {
    for (i, path) in prefixes.iter().enumerate() {
        match probe(hooks, path) {
            Ok(None) => return Ok(i),
            Ok(Some((attributes, tag))) => {
                if let Some(r) = attribute_refusal(attributes, tag) {
                    return Err(undecidable(format!(
                        "{:?} is a {r}: reparse points and placeholders are not supported on the data path",
                        path.display().to_string()
                    )));
                }
                if attributes & 0x10 == 0 {
                    return Err(undecidable(format!(
                        "{:?} is not a directory",
                        path.display().to_string()
                    )));
                }
            }
            // a creator holds a parent exclusively, so its children cannot be read yet: wait like a pin does
            Err(e) if e.raw_os_error() == Some(32) => return Err(Step::Busy),
            Err(e) => {
                return Err(undecidable(format!(
                    "cannot read {:?}: {e}",
                    path.display().to_string()
                )));
            }
        }
    }
    Ok(prefixes.len())
}

#[cfg(windows)]
fn pin(path: &Path, write: bool, hooks: &Hooks<'_>) -> Result<Pin, Step> {
    (hooks.at)(Point::BeforePin(path.to_path_buf()))?;
    match Pin::open(path, write) {
        Ok(pin) => Ok(pin),
        Err(PinError::Busy) => Err(Step::Busy),
        Err(PinError::Refused(r)) => Err(undecidable(format!(
            "{:?} is a {r}",
            path.display().to_string()
        ))),
        Err(PinError::Mismatch(m)) => Err(undecidable(format!("the path changed: {m}"))),
        Err(PinError::Io(e)) => Err(undecidable(format!(
            "cannot open {:?}: {e}",
            path.display().to_string()
        ))),
    }
}

/// The result of steps 1-3: the components of the path, how many of them exist, and the pin of the deepest one.
#[cfg(windows)]
struct Located {
    comps: Vec<String>,
    existing: usize,
    pin: Pin,
}

#[cfg(windows)]
impl Located {
    /// Whether the whole path exists (the pin is the path itself).
    fn complete(&self) -> bool {
        self.existing + 1 == self.comps.len()
    }
}

/// Steps 1-3 of an attempt, shared by both modes and by the external git directory: form → top-down probe of every
/// existing component → pin the deepest → the same probe again on the pinned chain.
#[cfg(windows)]
fn locate(dir: &Path, write: bool, hooks: &Hooks<'_>) -> Result<Located, Step> {
    // 1. form: an absolute local path, no UNC, device or relative component
    let comps =
        local_components(dir).map_err(|r| undecidable(format!("{}: {r}", dir.display())))?;
    let mut prefixes = Vec::new();
    let mut p = PathBuf::from(format!("{}\\", comps[0]));
    let drive = p.clone();
    for c in &comps[1..] {
        p = p.join(c);
        prefixes.push(p.clone());
    }
    // 2. every existing component, before anything is opened; 3. pin the deepest, then probe the pinned chain again
    let existing = existing_prefixes(&prefixes, hooks)?;
    let e_path = if existing == 0 {
        drive.clone()
    } else {
        prefixes[existing - 1].clone()
    };
    let pin_e = pin(&e_path, write, hooks)?;
    if existing_prefixes(&prefixes[..existing], hooks)? != existing {
        return Err(undecidable("the data path changed while it was checked"));
    }
    Ok(Located {
        comps,
        existing,
        pin: pin_e,
    })
}

#[cfg(windows)]
fn attempt(
    root: &Root,
    dir: &Path,
    record: &[u8],
    write: bool,
    hooks: &Hooks<'_>,
) -> Result<Admitted, Step> {
    let Located {
        comps,
        existing,
        pin: pin_e,
    } = locate(dir, write, hooks)?;
    // 4. relation to the root: the final path of E plus the part that does not exist yet
    let mut data_path = pin_e.path().to_path_buf();
    for c in &comps[existing + 1..] {
        data_path = data_path.join(c);
    }
    match overlaps(&data_path, root.path()) {
        Ok(false) => {}
        Ok(true) => {
            return Err(Step::Fail(refuse(
                Reason::InsideRoot,
                format!(
                    "the data directory {:?} equals, contains or lies inside the analysed root {:?}",
                    data_path.display().to_string(),
                    root.path().display().to_string()
                ),
            )));
        }
        Err(m) => return Err(undecidable(m)),
    }
    // 5. git relation of E and every ancestor up to the volume root; an error is "unknown", never "absent"
    for ancestor in pin_e.path().ancestors() {
        let found = |name: &str| -> Result<bool, Step> {
            let path = ancestor.join(name);
            probe(hooks, &path).map(|a| a.is_some()).map_err(|e| {
                undecidable(format!("cannot read {:?}: {e}", path.display().to_string()))
            })
        };
        if found(".git")? {
            return Err(Step::Fail(refuse(
                Reason::InGitWorktree,
                format!(
                    "{:?} holds .git: graph data is never stored inside a git worktree",
                    ancestor.display().to_string()
                ),
            )));
        }
        if found("HEAD")? & found("objects")? & found("refs")? {
            return Err(Step::Fail(refuse(
                Reason::RepositoryDir,
                format!(
                    "{:?} is a repository directory",
                    ancestor.display().to_string()
                ),
            )));
        }
    }
    // 6. creation, relative to the pin, one component at a time (a reader stops where a writer would create)
    let remainder = &comps[existing + 1..];
    if !write && !remainder.is_empty() {
        return Err(Step::Fail(refuse(
            Reason::NotCreated,
            format!("no graph exists yet at {:?}", dir.display().to_string()),
        )));
    }
    let mut cur = pin_e;
    for (i, name) in remainder.iter().enumerate() {
        // the data directory is <base>\provemap\repos\<repo-id>\<engine-id>: count from its end
        let first_file = match comps.len() - (existing + 1 + i) - 1 {
            0 => Some((Kind::Engine, OWNER_RECORD, record)),
            3 => Some((Kind::Base, IGNORE_FILE, IGNORE_BYTES)),
            _ => None,
        };
        cur = match first_file {
            Some((kind, file, bytes)) => {
                create_with_first_file(&cur, name, kind, file, bytes, write, hooks)?
            }
            None => match cur.create_child(name, false) {
                Ok(child) => child,
                Err(CreateError::Exists) => pin(&cur.path().join(name), write, hooks)?,
                Err(CreateError::Io(e)) => return Err(e.into()),
            },
        };
    }
    // 7. admission of the engine directory, under its pin
    admit_engine_dir(&cur, record)?;
    (hooks.at)(Point::Admitted)?;
    Ok(Admitted {
        dir: cur.path().to_path_buf(),
        _pin: cur,
    })
}

/// Creates a directory with a first file, or follows whoever created it. The creator holds the new directory
/// exclusively from the instant it exists until the first file is complete and closed, then hands it over: closes the
/// exclusive handle and reopens the directory shared, requiring the same full file identity.
#[cfg(windows)]
fn create_with_first_file(
    parent: &Pin,
    name: &str,
    kind: Kind,
    file: &str,
    bytes: &[u8],
    write: bool,
    hooks: &Hooks<'_>,
) -> Result<Pin, Step> {
    let child = match parent.create_child(name, true) {
        Ok(child) => child,
        // somebody else created it: a follower; a sharing violation while it is held makes the attempt wait
        Err(CreateError::Exists) => return pin(&parent.path().join(name), write, hooks),
        Err(CreateError::Io(e)) => return Err(e.into()),
    };
    (hooks.at)(Point::DirCreated(kind))?;
    let mut first = match child.create_file(file) {
        Ok(f) => f,
        Err(CreateError::Exists) => {
            return Err(Step::Fail(refuse(
                Reason::ForeignEntry,
                format!("{file} already exists in the directory just created"),
            )));
        }
        Err(CreateError::Io(e)) => return Err(e.into()),
    };
    let (head, tail) = bytes.split_at(bytes.len() / 2);
    first.write_all(head)?;
    (hooks.at)(Point::FirstFileOpen(kind))?;
    first.write_all(tail)?;
    first.flush()?;
    drop(first);
    let identity = child
        .identity()
        .map_err(|e| undecidable(format!("the file system gives no full file id: {e}")))?;
    let path = child.into_path();
    (hooks.at)(Point::HandOver(kind))?;
    let again = match Pin::open(&path, write) {
        Ok(p) => p,
        Err(PinError::Busy) => {
            return Err(undecidable(
                "the new directory was taken over during hand-over",
            ));
        }
        Err(e) => {
            return Err(undecidable(format!(
                "cannot reopen the new directory: {e:?}"
            )));
        }
    };
    match again.identity() {
        Ok(now) if now == identity => Ok(again),
        Ok(_) => Err(undecidable(format!(
            "{:?} was replaced while it was handed over; it is not adopted",
            path.display().to_string()
        ))),
        Err(e) => Err(undecidable(format!(
            "the file system gives no full file id: {e}"
        ))),
    }
}

/// An I/O error as a step: a sharing violation means a creator holds the directory, so the attempt waits.
#[cfg(windows)]
fn io_step(e: io::Error) -> Step {
    if e.raw_os_error() == Some(32) {
        Step::Busy
    } else {
        Step::Fail(PlacementError::Io(e))
    }
}

/// Read-only admission of an engine directory under its pin: only provemap's own regular files, and an owner record
/// that is exactly the one this build writes for this root and engine. Anything else is refused and left untouched.
#[cfg(windows)]
fn admit_engine_dir(pin: &Pin, record: &[u8]) -> Result<(), Step> {
    admit_engine_path(pin.path(), record)
}

/// [`admit_engine_dir`] for a directory that is only looked at (a sibling in `.provemap`): never opened for writing.
#[cfg(windows)]
fn admit_engine_path(dir: &Path, record: &[u8]) -> Result<(), Step> {
    use std::os::windows::fs::MetadataExt;
    let shown = || dir.display().to_string();
    let entries = std::fs::read_dir(dir).map_err(io_step)?;
    for entry in entries {
        let entry = entry.map_err(io_step)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let folded = name.to_ascii_lowercase();
        let meta = entry.metadata().map_err(io_step)?;
        let regular = meta.is_file() && attribute_refusal(meta.file_attributes(), 0).is_none();
        if !ENGINE_FILES.contains(&folded.as_str()) || !regular {
            return Err(Step::Fail(refuse(
                Reason::ForeignEntry,
                format!(
                    "{:?} holds {:?}, which is not provemap's own file; it is left untouched",
                    shown(),
                    name
                ),
            )));
        }
    }
    match std::fs::read(dir.join(OWNER_RECORD)) {
        Ok(bytes) if bytes == record => Ok(()),
        Ok(_) => Err(Step::Fail(refuse(
            Reason::NotOwned,
            format!(
                "{:?} carries an owner record for another root, engine or version; it is left untouched",
                shown()
            ),
        ))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(Step::Fail(refuse(
            Reason::NotOwned,
            format!(
                "{:?} has no owner record (an unlabelled, empty or half-created directory); remove it by hand if it is yours; it is left untouched",
                shown()
            ),
        ))),
        Err(e) => Err(io_step(e)),
    }
}

// ---- in-repository mode (architecture §2, spec B10(b)) ----

#[cfg(windows)]
const PROVEMAP: &str = ".provemap";
#[cfg(windows)]
const GIT_ENV: [&str; 3] = ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"];

/// An engine id as a directory name: sixteen lowercase hex digits.
#[cfg(windows)]
fn is_engine_name(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(windows)]
fn admit_in_repository(
    root: &Root,
    engine_id: &str,
    write: bool,
    hooks: &Hooks<'_>,
) -> Result<Admitted, PlacementError> {
    // git's own view of the repository may differ from the one on disk: refused first, for writers and readers
    for name in GIT_ENV {
        if (hooks.env)(name).is_some() {
            return Err(refuse(
                Reason::EnvGit,
                format!(
                    "{name} is set: in-repository data is not used while git's environment is overridden"
                ),
            ));
        }
    }
    if !is_engine_name(engine_id) {
        return Err(refuse(
            Reason::Undecidable,
            format!("{engine_id:?} is not an engine id (sixteen lowercase hex digits)"),
        ));
    }
    let repo = repo_id(&root.path().to_string_lossy());
    let record = owner_record(&repo, engine_id);
    let shown = root.path().join(PROVEMAP).join(engine_id);
    retrying(hooks, &shown, || {
        attempt_in_repository(root, &repo, engine_id, &record, write, hooks)
    })
}

#[cfg(windows)]
fn attempt_in_repository(
    root: &Root,
    repo: &str,
    engine_id: &str,
    record: &[u8],
    write: bool,
    hooks: &Hooks<'_>,
) -> Result<Admitted, Step> {
    // steps 1-3 of default mode on the root itself: the root stays pinned for the whole call
    let located = locate(root.path(), write, hooks)?;
    if !located.complete() {
        return Err(undecidable("the analysed root does not exist"));
    }
    let root_pin = located.pin;
    let provemap = root.path().join(PROVEMAP);
    let container = match probe(hooks, &provemap) {
        Ok(Some((attributes, tag))) => {
            if attribute_refusal(attributes, tag).is_some() || attributes & 0x10 == 0 {
                return Err(Step::Fail(refuse(
                    Reason::ForeignEntry,
                    format!(
                        "{:?} exists and is not a plain directory; it is left untouched",
                        provemap.display().to_string()
                    ),
                )));
            }
            // an existing container is admitted as found: the index is read only when it is created (a later
            // `git add -f` is the documented limit)
            pin(&provemap, write, hooks)?
        }
        Ok(None) => {
            if !write {
                return Err(Step::Fail(refuse(
                    Reason::NotCreated,
                    format!(
                        "no graph exists yet at {:?}",
                        provemap.display().to_string()
                    ),
                )));
            }
            // 1. the index of the repository (a `.git` directory or a `.git` file naming a git directory)
            let bytes = read_index(root, hooks)?;
            // 2. what it tracks
            match first_component_tracked(&bytes) {
                Ok(false) => {}
                Ok(true) => {
                    return Err(Step::Fail(refuse(
                        Reason::IndexTracked,
                        "the git index tracks a path under .provemap (or a spelling Windows resolves to it): in-repository data is not created".into(),
                    )));
                }
                Err(e) => return Err(index_unknown(e.to_string())),
            }
            (hooks.at)(Point::IndexRead)?;
            // 3. exclusive creation, with its first file; a collision makes this call a follower of the creator
            create_with_first_file(
                &root_pin,
                PROVEMAP,
                Kind::ProvemapDir,
                IGNORE_FILE,
                IGNORE_BYTES,
                write,
                hooks,
            )?
        }
        Err(e) if e.raw_os_error() == Some(32) => return Err(Step::Busy),
        Err(e) => {
            return Err(undecidable(format!(
                "cannot read {:?}: {e}",
                provemap.display().to_string()
            )));
        }
    };
    // the container holds only its `.gitignore` and admitted engine directories; a bad sibling refuses the whole
    // call before our own directory is created
    admit_container(&container, repo, engine_id)?;
    let engine_path = container.path().join(engine_id);
    let engine = match probe(hooks, &engine_path) {
        Ok(Some(_)) => pin(&engine_path, write, hooks)?,
        Ok(None) if !write => {
            return Err(Step::Fail(refuse(
                Reason::NotCreated,
                format!(
                    "no graph exists yet at {:?}",
                    engine_path.display().to_string()
                ),
            )));
        }
        Ok(None) => create_with_first_file(
            &container,
            engine_id,
            Kind::Engine,
            OWNER_RECORD,
            record,
            write,
            hooks,
        )?,
        Err(e) if e.raw_os_error() == Some(32) => return Err(Step::Busy),
        Err(e) => {
            return Err(undecidable(format!(
                "cannot read {:?}: {e}",
                engine_path.display().to_string()
            )));
        }
    };
    admit_engine_dir(&engine, record)?;
    (hooks.at)(Point::Admitted)?;
    Ok(Admitted {
        dir: engine.path().to_path_buf(),
        _pin: engine,
    })
}

#[cfg(windows)]
fn index_unknown(message: String) -> Step {
    Step::Fail(refuse(
        Reason::IndexUnknown,
        format!(
            "the git index cannot be read, so it is not known whether .provemap is tracked: {message}"
        ),
    ))
}

/// The index for the data directory's creation: one that is absent is unknown here.
#[cfg(windows)]
fn read_index(root: &Root, hooks: &Hooks<'_>) -> Result<Vec<u8>, Step> {
    repository_index(root, hooks)
        .map_err(index_unknown)?
        .ok_or_else(|| index_unknown("the index is missing".into()))
}

/// The bytes of the repository's index, `None` when there is none: `.git/index` through the confined reader, or, for a
/// `.git` file naming a git directory (a linked worktree, a submodule), the file `index` of that directory. This is the
/// only way to it (architecture §3's narrow exception), shared by discovery and the data directory's creation.
pub(crate) fn repository_index(root: &Root, hooks: &Hooks<'_>) -> Result<Option<Vec<u8>>, String> {
    match root.is_dir(".git") {
        Ok(true) => return read_file(root, ".git/index", MAX_INDEX_BYTES),
        Ok(false) => {}
        Err(e) => return Err(format!(".git: {e}")),
    }
    let file = read_file(root, ".git", 4096)?.ok_or(".git: missing")?;
    linked_index(root, &file, hooks)
}

fn read_file(root: &Root, rel: &str, max: u64) -> Result<Option<Vec<u8>>, String> {
    match root.read_up_to(rel, max) {
        Ok(f) => Ok(Some(f.bytes)),
        Err(ReadError::Refused(Refusal::Missing)) => Ok(None),
        Err(e) => Err(format!("{rel}: {e}")),
    }
}

/// The file `index` of the git directory the `.git` file names, after the same checks as a data path (form, top-down
/// probe, pin, probe again).
#[cfg(windows)]
fn linked_index(root: &Root, file: &[u8], hooks: &Hooks<'_>) -> Result<Option<Vec<u8>>, String> {
    let target = gitdir_path(root.path(), file)?;
    let located = match locate(&target, false, hooks) {
        Ok(l) => l,
        Err(Step::Fail(e)) => return Err(e.to_string()),
        Err(Step::Busy) => return Err("the git directory is held by another process".into()),
    };
    if !located.complete() {
        return Err("the git directory does not exist".into());
    }
    let gitdir = Root::new(located.pin.path()).map_err(|e| e.to_string())?;
    read_file(&gitdir, "index", MAX_INDEX_BYTES)
}

#[cfg(not(windows))]
fn linked_index(_: &Root, _: &[u8], _: &Hooks<'_>) -> Result<Option<Vec<u8>>, String> {
    Err("the index of a linked worktree or submodule is read on Windows only".into())
}

/// The git directory a `.git` file names, read as git's `read_gitfile_gently` does (git v2.55.0, setup.c): the exact prefix
/// `gitdir: `, then the path with only the trailing CR and LF bytes removed; every other byte, a leading or a trailing
/// space included, belongs to the path. The path is absolute and local, or relative to the root; of the relative form
/// only leading `..` components are followed (they leave the root by its own, already final, path), because a `..` after
/// a name could cross a link. Anything else is an error, never another path.
#[cfg(windows)]
fn gitdir_path(root: &Path, file: &[u8]) -> Result<PathBuf, String> {
    use std::path::Component;
    let text = std::str::from_utf8(file).map_err(|_| ".git is not UTF-8".to_string())?;
    let line = text
        .strip_prefix("gitdir: ")
        .ok_or_else(|| ".git does not start with \"gitdir: \"".to_string())?
        .trim_end_matches(['\n', '\r']);
    if line.is_empty() || line.contains(['\n', '\r', '\0']) {
        return Err(".git does not hold one gitdir path".into());
    }
    let path = Path::new(line);
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    let mut out = root.to_path_buf();
    let mut named = false;
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir if !named && out.pop() => {}
            Component::Normal(n) => {
                named = true;
                out.push(n);
            }
            _ => {
                return Err(format!(
                    "the gitdir path {line:?} is not a plain relative or local absolute path"
                ));
            }
        }
    }
    Ok(out)
}

#[cfg(all(test, windows))]
mod tests {
    use super::gitdir_path;
    use std::path::{Path, PathBuf};

    #[test]
    fn the_gitdir_file_is_read_as_git_reads_it() {
        let root = Path::new(r"C:\r");
        let at = |text: &str| gitdir_path(root, text.as_bytes());
        assert_eq!(at("gitdir: meta\n").unwrap(), PathBuf::from(r"C:\r\meta"));
        assert_eq!(at("gitdir: meta\r\n").unwrap(), PathBuf::from(r"C:\r\meta"));
        assert_eq!(at("gitdir: meta").unwrap(), PathBuf::from(r"C:\r\meta"));
        // every other byte belongs to the path: a leading space names another directory
        assert_eq!(at("gitdir:  meta\n").unwrap(), PathBuf::from(r"C:\r\ meta"));
        assert_eq!(at("gitdir: meta \n").unwrap(), PathBuf::from(r"C:\r\meta "));
        // a lone space is a path to git too (a name Windows then cannot resolve: the pin refuses it later)
        assert_eq!(at("gitdir:  \n").unwrap(), PathBuf::from(r"C:\r\ "));
        assert_eq!(at("gitdir: ../up/x\n").unwrap(), PathBuf::from(r"C:\up\x"));
        assert_eq!(
            at("gitdir: D:/abs/dir\n").unwrap(),
            PathBuf::from("D:/abs/dir")
        );
        // other forms are errors, never another path
        for bad in [
            "gitdir:meta\n",
            "gitdir: \n",
            "gitdir: ",
            " gitdir: meta",
            "GITDIR: meta",
            "gitdir:\tmeta",
            "gitdir: a\nb\n",
            "gitdir: a\0b",
            "gitdir: a/../b",
            "gitdir: \\x",
            "gitdir: C:x",
        ] {
            assert!(at(bad).is_err(), "{bad:?}");
        }
        assert!(gitdir_path(root, b"gitdir: \xff").is_err());
    }
}

/// Read-only admission of the `.provemap` directory under its pin: only `.gitignore` with the exact bytes and engine
/// directories (sixteen lowercase hex digits). Every engine directory, ours or another build's, must pass the engine
/// admission with its own name as engine id; ours is admitted separately, under its own pin. A sibling is only looked
/// at, never opened for writing, reset, repaired or deleted.
#[cfg(windows)]
fn admit_container(container: &Pin, repo: &str, own: &str) -> Result<(), Step> {
    use std::os::windows::fs::MetadataExt;
    let dir = container.path();
    let foreign = |what: &str| {
        Step::Fail(refuse(
            Reason::ForeignEntry,
            format!(
                "{:?} holds {what}, which is not provemap's own; it is left untouched",
                dir.display().to_string()
            ),
        ))
    };
    let mut ignore = false;
    for entry in std::fs::read_dir(dir).map_err(io_step)? {
        let entry = entry.map_err(io_step)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let meta = entry.metadata().map_err(io_step)?;
        let plain = attribute_refusal(meta.file_attributes(), 0).is_none();
        if name.eq_ignore_ascii_case(IGNORE_FILE) {
            if !plain
                || !meta.is_file()
                || std::fs::read(entry.path()).map_err(io_step)? != IGNORE_BYTES
            {
                return Err(Step::Fail(refuse(
                    Reason::NotOwned,
                    format!(
                        "{:?} holds a {IGNORE_FILE} that is not exactly ours; it is left untouched",
                        dir.display().to_string()
                    ),
                )));
            }
            ignore = true;
        } else if is_engine_name(&name) && meta.is_dir() && plain {
            if name != own {
                admit_engine_path(&entry.path(), &owner_record(repo, &name))?;
            }
        } else {
            return Err(foreign(&format!("{name:?}")));
        }
    }
    if ignore {
        Ok(())
    } else {
        Err(Step::Fail(refuse(
            Reason::NotOwned,
            format!(
                "{:?} has no {IGNORE_FILE} (an empty or half-created directory); it is left untouched",
                dir.display().to_string()
            ),
        )))
    }
}
