//! Discovery (docs/architecture.md §3, step 1): which files under the root are indexed. The walk and the check of a
//! single path apply the same rules, so an update by path agrees with a full walk. An ignore rule hides no file that
//! git tracks: the index says which, and in a directory a rule ignores only those files are walked.

use crate::confine::{ReadError, Refusal, Root, check_component, check_rel, fold_case, mtime_ns};
use crate::data_name::is_data_name;
use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::collections::{BTreeSet, HashMap};
use std::io;

/// The most bytes of `.git/info/exclude` whose text is kept in `walk_inputs` (a larger file is not kept).
pub(crate) const EXCLUDE_TEXT_BYTES: u64 = 64 << 10;

/// Directory and file names never indexed, compared case-insensitively. `.provemap` is the in-repository data
/// directory; its other spellings (an alternate data stream, trailing dots and spaces, the 8.3 alias) are matched by
/// [`is_data_name`] wherever this list is used.
pub const BUILT_IN: &[&str] = &[".git", ".provemap", "node_modules"];

/// Extensions of the .NET project files that make the `bin` and `obj` beside them build output.
const DOTNET_PROJECTS: [&str; 3] = [".csproj", ".fsproj", ".vbproj"];

/// Whether a file of this name can make a directory beside it a build directory (see [Rules::build_output]).
pub(crate) fn build_evidence(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == "cargo.toml" || DOTNET_PROJECTS.iter().any(|e| name.ends_with(e))
}

/// A file the walk found, with the size and modification time from its directory entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub rel: String,
    pub size: u64,
    pub mtime_ns: i64,
}

/// A path's discovery decision, before its content is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    Admitted,
    /// Ignored by a built-in name, a nested repository or an ignore file: not reported.
    Ignored,
    /// Refused or skipped by the rules of §10: reported.
    Skipped(Refusal),
    Unavailable,
}

/// Ignore rules, with each directory's `.gitignore` read once through the confined root.
pub struct Rules<'a> {
    root: &'a Root,
    ignores: HashMap<String, Result<Option<Gitignore>, ()>>,
    exclude: Option<Gitignore>,
    exclude_text: Option<Option<String>>,
    exclude_unavailable: bool,
    work_tree: bool,
    /// The files git tracks, by [index_key], or why its index cannot be read; `None` until a rule ignores something.
    tracked: Option<Result<BTreeSet<String>, String>>,
}

fn built_in(name: &str) -> bool {
    let folded = fold_case(name);
    is_data_name(name.as_bytes()) || BUILT_IN.iter().any(|b| fold_case(b) == folded)
}

fn parent(rel: &str) -> &str {
    rel.rfind('/').map_or("", |i| &rel[..i])
}

/// A path as the index and the walk are compared: Windows names one file in any case.
fn index_key(rel: &str) -> String {
    if cfg!(windows) {
        fold_case(rel)
    } else {
        rel.to_string()
    }
}

/// The files the index tracks; a missing index tracks none. A name that is not UTF-8 is never walked.
fn load_tracked(root: &Root) -> Result<BTreeSet<String>, String> {
    let said = |why: String| format!("the git index cannot be read: {why}");
    let Some(bytes) =
        crate::placement::repository_index(root, &crate::data_dir::Hooks::none()).map_err(said)?
    else {
        return Ok(BTreeSet::new());
    };
    // what the reader trips over (a split index's empty names, a missing checksum) is not why: name no single cause
    let names = crate::git_index::tracked_files(&bytes).map_err(|_| {
        said("it is damaged, over the reader's limits or in a form provemap does not read (split or sparse index, SHA-256 repository, index.skipHash)".into())
    })?;
    Ok(names
        .into_iter()
        .filter_map(|n| String::from_utf8(n).ok())
        .map(|n| index_key(&n))
        .collect())
}

impl<'a> Rules<'a> {
    pub fn new(root: &'a Root) -> Rules<'a> {
        // inside a work tree git's own rules say what is build output; only the root is looked at, never above it
        let (work_tree, git_unavailable) = match root.exists(".git") {
            Ok(found) => (found, false),
            Err(ReadError::Io(_)) => (false, true),
            Err(ReadError::Refused(_)) => (true, false),
        };
        // .git/info/exclude applies only when .git is a directory; a worktree's exclude file lies outside the root
        let (exclude, exclude_text, exclude_unavailable) = match root.exists(".git/info") {
            Ok(true) => match root.read(".git/info/exclude") {
                Ok(f) => {
                    let text = String::from_utf8_lossy(&f.bytes);
                    (
                        Self::load(root, "", &text),
                        Some(
                            (f.size <= crate::settings::get().graph.inputs.exclude_text_bytes)
                                .then(|| text.into_owned()),
                        ),
                        false,
                    )
                }
                Err(ReadError::Io(_)) => (None, None, true),
                Err(ReadError::Refused(Refusal::Missing)) => (None, None, false),
                Err(ReadError::Refused(_)) => (None, Some(None), false),
            },
            Err(ReadError::Io(_)) => (None, None, true),
            _ => (None, None, false),
        };
        Rules {
            root,
            ignores: HashMap::new(),
            exclude,
            exclude_text,
            exclude_unavailable: exclude_unavailable || git_unavailable,
            work_tree,
            tracked: None,
        }
    }

    /// Whether git tracks this file, or a file below this directory. The index only ever admits a path the walk or a
    /// caller already has; no path in it is opened. One that cannot be read tracks nothing here.
    fn tracks(&mut self, rel: &str, is_dir: bool) -> bool {
        if !self.work_tree {
            return false;
        }
        let root = self.root;
        let Ok(files) = self.tracked.get_or_insert_with(|| load_tracked(root)) else {
            return false;
        };
        let key = index_key(rel);
        if !is_dir {
            return files.contains(&key);
        }
        let below = key + "/";
        files
            .range(below.clone()..)
            .next()
            .is_some_and(|f| f.starts_with(&below))
    }

    /// Why tracked files that an ignore rule matches may be missing from what these rules admitted.
    pub(crate) fn tracked_unknown(&self) -> Option<&str> {
        self.tracked.as_ref()?.as_ref().err().map(String::as_str)
    }

    pub(crate) fn work_tree(&self) -> bool {
        self.work_tree
    }

    /// Whether a directory is build output by evidence, asked only outside a work tree: `target` beside
    /// `Cargo.toml`, `bin` and `obj` beside a .NET project file. Read from disk each time: a watcher keeps [Rules].
    fn build_output(&self, rel: &str, name: &str) -> Result<bool, ()> {
        let dir = parent(rel);
        match fold_case(name) {
            n if n == fold_case("target") => {
                let manifest = if dir.is_empty() {
                    "Cargo.toml".to_string()
                } else {
                    format!("{dir}/Cargo.toml")
                };
                match self.root.exists(&manifest) {
                    // a directory of that name is no manifest
                    Ok(found) => Ok(found
                        && std::fs::symlink_metadata(self.root.path().join(&manifest))
                            .is_ok_and(|m| m.is_file())),
                    Err(ReadError::Refused(_)) => Ok(false),
                    Err(ReadError::Io(_)) => Err(()),
                }
            }
            n if n == fold_case("bin") || n == fold_case("obj") => {
                // `dir` is admitted, so it is no link
                for entry in std::fs::read_dir(self.root.path().join(dir)).map_err(drop)? {
                    let entry = entry.map_err(drop)?;
                    let file = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if DOTNET_PROJECTS.iter().any(|e| file.ends_with(e))
                        && entry.file_type().map_err(drop)?.is_file()
                    {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    pub(crate) fn exclude_text(&self) -> Option<Option<&str>> {
        self.exclude_text.as_ref().map(|s| s.as_deref())
    }

    pub(crate) fn exclude_unavailable(&self) -> bool {
        self.exclude_unavailable
    }

    fn load(root: &Root, dir: &str, text: &str) -> Option<Gitignore> {
        let base = if dir.is_empty() {
            root.path().to_path_buf()
        } else {
            root.path().join(dir)
        };
        let mut builder = GitignoreBuilder::new(base);
        for line in text.lines() {
            // an invalid pattern is skipped, as git does
            let _ = builder.add_line(None, line);
        }
        builder.build().ok()
    }

    fn dir_ignore(&mut self, dir: &str) -> Result<Option<&Gitignore>, ()> {
        if !self.ignores.contains_key(dir) {
            let file = if dir.is_empty() {
                ".gitignore".to_string()
            } else {
                format!("{dir}/.gitignore")
            };
            let loaded = match self.root.read(&file) {
                Ok(f) => Ok(Self::load(
                    self.root,
                    dir,
                    &String::from_utf8_lossy(&f.bytes),
                )),
                Err(ReadError::Refused(_)) => Ok(None),
                Err(ReadError::Io(_)) => Err(()),
            };
            self.ignores.insert(dir.to_string(), loaded);
        }
        match &self.ignores[dir] {
            Ok(loaded) => Ok(loaded.as_ref()),
            Err(()) => Err(()),
        }
    }

    /// Whether ignore files exclude `rel`; the deepest matching rule wins, `.git/info/exclude` last.
    fn ignored(&mut self, rel: &str, is_dir: bool) -> Result<bool, ()> {
        if self.exclude_unavailable {
            return Err(());
        }
        let abs = self.root.path().join(rel);
        let mut dir = parent(rel);
        loop {
            if let Some(m) = self.dir_ignore(dir)? {
                match m.matched(&abs, is_dir) {
                    Match::Ignore(_) => return Ok(true),
                    Match::Whitelist(_) => return Ok(false),
                    Match::None => {}
                }
            }
            if dir.is_empty() {
                break;
            }
            dir = parent(dir);
        }
        Ok(matches!(
            self.exclude.as_ref().map(|m| m.matched(&abs, is_dir)),
            Some(Match::Ignore(_))
        ))
    }

    /// The rules for one entry whose parent is admitted: the decision, whether it is a nested repository, and whether
    /// an ignore rule matches it, so that below it only what git tracks is admitted. `in_ignored`: a rule matches a
    /// directory above it.
    fn entry(
        &mut self,
        rel: &str,
        name: &str,
        is_dir: bool,
        in_ignored: bool,
    ) -> (Admission, bool, bool) {
        // inside an ignored directory nothing but what git tracks is looked at
        if in_ignored && !self.tracks(rel, is_dir) {
            return (Admission::Ignored, false, false);
        }
        if let Err(r) = check_component(name) {
            return (Admission::Skipped(r), false, false);
        }
        if built_in(name) {
            return (Admission::Ignored, false, false);
        }
        if is_dir {
            match self.root.repository_marker(&format!("{rel}/.git")) {
                Ok(true) => return (Admission::Ignored, true, false),
                Err(ReadError::Io(_)) => return (Admission::Unavailable, false, false),
                Err(ReadError::Refused(Refusal::ReparsePoint | Refusal::Placeholder)) => {
                    return (
                        Admission::Skipped(
                            self.root
                                .entry_refusal(rel)
                                .unwrap_or(Refusal::ReparsePoint),
                        ),
                        false,
                        false,
                    );
                }
                _ => {}
            }
            if !self.work_tree {
                match self.build_output(rel, name) {
                    Ok(true) => return (Admission::Ignored, false, false),
                    Ok(false) => {}
                    Err(()) => return (Admission::Unavailable, false, false),
                }
            }
        }
        let ignored = if in_ignored {
            Ok(true)
        } else {
            self.ignored(rel, is_dir)
        };
        match ignored {
            Ok(false) => (Admission::Admitted, false, false),
            Ok(true) if self.tracks(rel, is_dir) => (Admission::Admitted, false, true),
            Ok(true) => (Admission::Ignored, false, false),
            Err(()) => (Admission::Unavailable, false, false),
        }
    }

    /// The decision for a file path: every ancestor directory and the file itself, as the walk decides them.
    pub fn admit(&mut self, rel: &str) -> Admission {
        self.admit_as(rel, false)
    }

    /// The decision for a directory path, as the walk decides whether to enter it.
    pub fn admit_dir(&mut self, rel: &str) -> Admission {
        self.admit_as(rel, true)
    }

    fn admit_as(&mut self, rel: &str, last_is_dir: bool) -> Admission {
        let parts = match check_rel(rel) {
            Ok(p) => p,
            Err(r) => return Admission::Skipped(r),
        };
        let mut in_ignored = false;
        for i in 0..parts.len() {
            let path = parts[..=i].join("/");
            let is_dir = i + 1 < parts.len() || last_is_dir;
            match self.entry(&path, parts[i], is_dir, in_ignored) {
                (Admission::Admitted, _, ignored) => in_ignored = ignored,
                (other, ..) => return other,
            }
            // as the walk does: a linked or placeholder directory is not entered
            if is_dir && let Some(r) = self.root.entry_refusal(&path) {
                return Admission::Skipped(r);
            }
        }
        Admission::Admitted
    }
}

/// An entry the walk did not enter or read that resolution needs to know of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Hidden {
    /// A nested repository or worktree.
    Repository,
    /// A `node_modules` directory; `false` when it is a link or placeholder, which nothing may enter.
    Packages(bool),
    /// Another ignored entry (`true`: a directory), which tsc's default `include` may still take, or a file the walk
    /// skipped (too large, a name it refuses) that may declare an ambient module.
    Ignored(bool),
    /// A link or placeholder the walk does not follow (`true`: it may be a directory).
    Link(bool),
}

/// Whether an entry directly inside a `node_modules` is left out of the package scan and its watch (architecture §7):
/// no package name starts with `.`, so `.bin` and `.cache` are reached by no specifier; `.pnpm` stays, being where
/// pnpm's links point.
pub fn package_cache(name: &str) -> bool {
    name.starts_with('.') && !name.eq_ignore_ascii_case(".pnpm")
}

/// Whether a file name is one that may declare an ambient module (a TypeScript file, or a JavaScript file under
/// `allowJs`); one the walk ignores or skips is scanned.
pub fn ambient_source(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"]
        .iter()
        .any(|e| name.ends_with(e))
}

/// Admitted files (sorted by path), the paths skipped by §10 with reasons, and the nested repositories, worktrees,
/// `node_modules` directories, other ignored directories and TypeScript files, links and placeholders the walk did not
/// enter or read (sorted).
pub type Discovery = (Vec<Entry>, Vec<(String, Refusal)>, Vec<(String, Hidden)>);

/// Walks the root: admitted files (sorted by path) and the paths skipped by §10, with reasons.
pub fn discover(root: &Root) -> io::Result<Discovery> {
    let mut rules = Rules::new(root);
    discover_with_rules(root, &mut rules)
}

pub(crate) fn discover_with_rules(root: &Root, rules: &mut Rules<'_>) -> io::Result<Discovery> {
    let unavailable = || io::Error::other("discovery rules are unavailable");
    if rules.exclude_unavailable {
        return Err(unavailable());
    }
    let (mut files, mut skipped, mut hidden) = (Vec::new(), Vec::new(), Vec::new());
    // with each directory, whether a rule ignores it
    let mut stack = vec![(String::new(), false)];
    while let Some((dir, in_ignored)) = stack.pop() {
        let abs = if dir.is_empty() {
            root.path().to_path_buf()
        } else {
            root.path().join(&dir)
        };
        let mut entries: Vec<_> = std::fs::read_dir(&abs)?.collect::<io::Result<_>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                skipped.push((
                    format!("{dir}/{}", entry.file_name().to_string_lossy()),
                    Refusal::Syntax,
                ));
                continue;
            };
            // the data directory is never part of the graph, whatever it is on disk (link, placeholder, file)
            if is_data_name(name.as_bytes()) {
                continue;
            }
            let rel = if dir.is_empty() {
                name.clone()
            } else {
                format!("{dir}/{name}")
            };
            // the entry's own metadata comes from the directory listing; nothing is opened
            let meta = entry.metadata()?;
            let packages = name.eq_ignore_ascii_case("node_modules");
            if let Some(r) = refusal_of(&meta) {
                if packages {
                    hidden.push((rel, Hidden::Packages(false)));
                    continue;
                }
                let admission = rules.entry(&rel, &name, false, in_ignored).0;
                if admission == Admission::Unavailable {
                    return Err(unavailable());
                }
                if admission != Admission::Ignored {
                    skipped.push((rel.clone(), r));
                }
                hidden.push((rel, Hidden::Link(maybe_dir(&meta))));
                continue;
            }
            let is_dir = meta.is_dir();
            let (admission, repository, ignored) = rules.entry(&rel, &name, is_dir, in_ignored);
            match admission {
                Admission::Unavailable => return Err(unavailable()),
                Admission::Ignored if is_dir && packages => {
                    hidden.push((rel, Hidden::Packages(true)))
                }
                Admission::Ignored if name.eq_ignore_ascii_case(".git") => {}
                Admission::Ignored => {
                    if repository {
                        hidden.push((rel, Hidden::Repository));
                    } else if is_dir || ambient_source(&name) {
                        hidden.push((rel, Hidden::Ignored(is_dir)));
                    }
                }
                Admission::Skipped(r) => {
                    // a directory skipped for its name is not entered: what it may declare is unknown
                    if is_dir || ambient_source(&name) {
                        hidden.push((rel.clone(), Hidden::Ignored(is_dir)));
                    }
                    skipped.push((rel, r))
                }
                Admission::Admitted if is_dir => stack.push((rel, ignored)),
                Admission::Admitted
                    if meta.len() > crate::settings::get().graph.inputs.max_file_bytes =>
                {
                    if ambient_source(&name) {
                        hidden.push((rel.clone(), Hidden::Ignored(false)));
                    }
                    skipped.push((rel, Refusal::TooLarge))
                }
                Admission::Admitted => files.push(Entry {
                    rel,
                    size: meta.len(),
                    mtime_ns: mtime_ns(&meta),
                }),
            }
        }
    }
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    skipped.sort();
    hidden.sort();
    Ok((files, skipped, hidden))
}

#[cfg(windows)]
pub(crate) fn refusal_of(meta: &std::fs::Metadata) -> Option<Refusal> {
    use std::os::windows::fs::MetadataExt;
    if meta.file_type().is_symlink() {
        return Some(Refusal::ReparsePoint);
    }
    crate::confine::attribute_refusal(meta.file_attributes(), 0)
}

/// Whether a link or placeholder may be a directory, from its own directory entry.
#[cfg(windows)]
pub(crate) fn maybe_dir(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x10 != 0
}

#[cfg(not(windows))]
pub(crate) fn maybe_dir(_meta: &std::fs::Metadata) -> bool {
    true // a symbolic link's own entry does not say
}

#[cfg(not(windows))]
pub(crate) fn refusal_of(meta: &std::fs::Metadata) -> Option<Refusal> {
    meta.file_type()
        .is_symlink()
        .then_some(Refusal::ReparsePoint)
}
