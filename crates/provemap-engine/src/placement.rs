//! The product's placement of the data directory (docs/architecture.md §2; spec B10(a), (c)). Windows only; elsewhere
//! every call refuses.
//!
//! Order for an admission attempt: form of the path → top-down probe of every existing component (`attribute_refusal`:
//! every reparse tag and placeholder) → pin the deepest existing directory E → the same probe again on the pinned chain →
//! relation to the root → git relation → creation relative to the pin, one component at a time → admission of the engine
//! directory under its pin. The first create is after every check; nothing created is found again by path before it is
//! pinned (see [`crate::pin`]). A sharing violation anywhere means a creator holds a new directory exclusively: the whole
//! attempt is repeated until one deadline, then it refuses with `init_incomplete`.

use crate::confine::{Root, attribute_refusal, local_components, probe_attributes};
use crate::data_dir::{
    Admitted, ENGINE_FILES, Hooks, IGNORE_BYTES, IGNORE_FILE, Kind, OWNER_RECORD, Placement,
    PlacementError, Point, Reason, data_dir, overlaps, owner_record, repo_id,
};
use crate::pin::{CreateError, Pin, PinError};
use crate::store::POLL;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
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
    let Placement::External { base } = placement;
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
    // one deadline for the whole admission, however many attempts the waits cost
    let deadline = Instant::now() + hooks.window;
    loop {
        match attempt(root, &dir, &record, write, hooks) {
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
            Err(Step::Busy) => std::thread::sleep(POLL),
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

#[cfg(windows)]
fn attempt(
    root: &Root,
    dir: &Path,
    record: &[u8],
    write: bool,
    hooks: &Hooks<'_>,
) -> Result<Admitted, Step> {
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

/// Read-only admission of an engine directory under its pin: only provemap's own regular files, and an owner record
/// that is exactly the one this build writes for this root and engine. Anything else is refused and left untouched.
#[cfg(windows)]
fn admit_engine_dir(pin: &Pin, record: &[u8]) -> Result<(), Step> {
    use std::os::windows::fs::MetadataExt;
    let dir = pin.path();
    let shown = || dir.display().to_string();
    let entries = std::fs::read_dir(dir)?;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let folded = name.to_ascii_lowercase();
        let meta = entry.metadata()?;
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
        Err(e) => Err(e.into()),
    }
}
