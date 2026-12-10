//! Discovery (docs/architecture.md §3, step 1): which files under the root are indexed. The walk and the check of a
//! single path apply the same rules, so an update by path agrees with a full walk.

use crate::confine::{
    MAX_FILE, ReadError, Refusal, Root, check_component, check_rel, fold_case, mtime_ns,
};
use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::collections::HashMap;
use std::io;

/// Directory and file names never indexed, compared case-insensitively.
pub const BUILT_IN: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "bin",
    "obj",
    "dist",
    "build",
];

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
    cache_misses: bool,
    exclude: Option<Gitignore>,
    exclude_text: Option<Option<String>>,
    exclude_unavailable: bool,
}

fn built_in(name: &str) -> bool {
    let folded = fold_case(name);
    BUILT_IN.iter().any(|b| fold_case(b) == folded)
}

fn parent(rel: &str) -> &str {
    rel.rfind('/').map_or("", |i| &rel[..i])
}

impl<'a> Rules<'a> {
    pub fn new(root: &'a Root) -> Rules<'a> {
        // .git/info/exclude applies only when .git is a directory; a worktree's exclude file lies outside the root
        #[cfg(test)]
        crate::watch::trace::control_observed("exclude");
        let (exclude, exclude_text, exclude_unavailable) = match root.exists(".git/info") {
            // control reads, bound to their logical paths: an aliased `info` yields no rules and records `null`
            Ok(true) => match root
                .control_dir(".git/info")
                .and_then(|()| root.read_control(".git/info/exclude", crate::confine::MAX_FILE))
            {
                Ok(f) => {
                    let text = String::from_utf8_lossy(&f.bytes);
                    (
                        Self::load(root, "", &text),
                        Some((f.size <= 64 << 10).then(|| text.into_owned())),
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
            cache_misses: true,
            exclude,
            exclude_text,
            exclude_unavailable,
        }
    }

    pub(crate) fn for_watch(root: &'a Root) -> Rules<'a> {
        // A stream of unrelated names must not turn missing rule files into a retained path list.
        Rules {
            cache_misses: false,
            ..Self::new(root)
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
            #[cfg(test)]
            crate::watch::trace::control_observed("gitignore");
            let loaded = match self.root.read_control(&file, crate::confine::MAX_FILE) {
                Ok(f) => Ok(Self::load(
                    self.root,
                    dir,
                    &String::from_utf8_lossy(&f.bytes),
                )),
                Err(ReadError::Refused(_)) => Ok(None),
                Err(ReadError::Io(_)) => Err(()),
            };
            if !self.cache_misses && !matches!(&loaded, Ok(Some(_))) {
                return loaded.map(|_| None);
            }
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

    /// The rules for one entry whose parent is admitted.
    fn entry(&mut self, rel: &str, name: &str, is_dir: bool) -> (Admission, bool) {
        if let Err(r) = check_component(name) {
            return (Admission::Skipped(r), false);
        }
        if built_in(name) {
            return (Admission::Ignored, false);
        }
        if is_dir {
            match self.root.repository_marker(&format!("{rel}/.git")) {
                Ok(true) => return (Admission::Ignored, true),
                Err(ReadError::Io(_)) => return (Admission::Unavailable, false),
                Err(ReadError::Refused(Refusal::ShortName)) => {
                    return (Admission::Skipped(Refusal::ShortName), false);
                }
                Err(ReadError::Refused(Refusal::ReparsePoint | Refusal::Placeholder)) => {
                    return (
                        Admission::Skipped(
                            self.root
                                .entry_refusal(rel)
                                .unwrap_or(Refusal::ReparsePoint),
                        ),
                        false,
                    );
                }
                _ => {}
            }
        }
        (
            match self.ignored(rel, is_dir) {
                Ok(true) => Admission::Ignored,
                Ok(false) => Admission::Admitted,
                Err(()) => Admission::Unavailable,
            },
            false,
        )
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
        for i in 0..parts.len() {
            let path = parts[..=i].join("/");
            let is_dir = i + 1 < parts.len() || last_is_dir;
            // a directory spelled as an 8.3 alias of another entry would take that entry's marker and rules
            if is_dir && let Some(r) = self.root.short_name_refusal(&path) {
                return Admission::Skipped(r);
            }
            match self.entry(&path, parts[i], is_dir).0 {
                Admission::Admitted => {}
                other => return other,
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
    let mut stack = vec![String::new()];
    while let Some(dir) = stack.pop() {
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
                let admission = rules.entry(&rel, &name, false).0;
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
            let (admission, repository) = rules.entry(&rel, &name, is_dir);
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
                Admission::Admitted if is_dir => stack.push(rel),
                Admission::Admitted if meta.len() > MAX_FILE => {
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

#[cfg(all(test, windows))]
mod tests {
    use super::{Admission, Rules};
    use crate::confine::Root;
    use crate::test_fixtures::{evidence, set_short_name, temp_fixture};
    use std::path::PathBuf;

    /// MARKALS aliases a directory holding a nested repository marker and RULEALS one holding a .gitignore.
    fn nested_aliases(case: &str) -> (PathBuf, Root) {
        let base = temp_fixture(case);
        let root = base.join("root");
        std::fs::create_dir_all(root.join("marker_owner").join(".git")).unwrap();
        std::fs::write(root.join("marker_owner").join("x.toy"), "def x\n").unwrap();
        std::fs::create_dir_all(root.join("rules_owner")).unwrap();
        std::fs::write(root.join("rules_owner").join(".gitignore"), "x.toy\n").unwrap();
        std::fs::write(root.join("rules_owner").join("x.toy"), "def x\n").unwrap();
        set_short_name(&root.join("marker_owner"), "MARKALS");
        set_short_name(&root.join("rules_owner"), "RULEALS");
        let r = Root::new(&root).unwrap();
        assert_eq!(r.disk_rel("MARKALS").as_deref(), Some("marker_owner"));
        assert_eq!(r.disk_rel("RULEALS").as_deref(), Some("rules_owner"));
        (base, r)
    }

    #[test]
    fn revision15_nested_marker_parent_alias_is_refused_before_bytes() {
        let (base, r) = nested_aliases("nested-marker-alias");
        let (marker, reads) = reads_during(|| Rules::new(&r).admit("MARKALS/x.toy"));
        drop(r);
        evidence(
            &base,
            &format!("MARKALS/x.toy: {marker:?}\nreads: {reads:?}\n"),
        );
        assert!(
            matches!(marker, Admission::Skipped(_)),
            "an aliased parent of another directory's nested repository marker was not refused before bytes: {marker:?}"
        );
        assert!(
            !reads.iter().any(|rel| rel.starts_with("marker_owner/")),
            "bytes were read behind the alias: {reads:?}"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn revision15_gitignore_parent_alias_is_refused_before_bytes() {
        let (base, r) = nested_aliases("gitignore-alias");
        let (ignore, reads) = reads_during(|| Rules::new(&r).admit("RULEALS/x.toy"));
        drop(r);
        evidence(
            &base,
            &format!("RULEALS/x.toy: {ignore:?}\nreads: {reads:?}\n"),
        );
        assert!(
            matches!(ignore, Admission::Skipped(_)),
            "an aliased parent of another directory's .gitignore was not refused before bytes: {ignore:?}"
        );
        assert!(
            !reads.iter().any(|rel| rel.starts_with("rules_owner/")),
            "bytes were read behind the alias: {reads:?}"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// The confined byte reads (S-R) of this thread while `f` runs, by canonical root-relative path.
    fn reads_during<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
        let counters = std::sync::Arc::new(crate::watch::trace::Counters::default());
        crate::watch::trace::install_counters(counters.clone());
        let value = f();
        let reads = counters
            .reads
            .lock()
            .unwrap()
            .iter()
            .map(|(rel, _, _)| rel.clone())
            .collect();
        (value, reads)
    }

    fn head_of(
        r: &Root,
        data: &std::path::Path,
    ) -> Result<Option<String>, crate::confine::ReadError> {
        let ix = crate::index::Indexer::new(
            r.clone(),
            crate::store::Writer::open(data).unwrap().unwrap(),
            crate::toy::Toy,
        );
        ix.head()
    }

    fn set_attributes(path: &std::path::Path, add: u32) {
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

    fn junction(link: &std::path::Path, target: &std::path::Path) {
        let status = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J {link:?} {target:?}");
    }

    /// O-12 (R6 F4): a control component that is an alias of another entry, a junction, an offline file or
    /// exclusively locked is never read: the S-R counter shows no byte read of the entry behind it, and the caller keeps
    /// a typed outcome (the alias cases: `short_name`). The alias cases fail until stage 4 binds control reads to the
    /// exact canonical identity; the other cases are existing refusals.
    #[test]
    fn revision15_control_components_refused_or_unavailable_are_never_read() {
        let base = temp_fixture("control-components");
        let mut report = String::new();
        let mut failures = vec![];
        let case = |name: &str| {
            let root = base.join(name).join("root");
            std::fs::create_dir_all(root.join(".git")).unwrap();
            std::fs::write(root.join("x.toy"), "def x\n").unwrap();
            (root, base.join(name).join("data"))
        };

        // HEAD alias: no literal HEAD; another file in .git carries the short name HEAD.
        let (root, data) = case("head-alias");
        std::fs::write(
            root.join(".git/other-head-longname"),
            "ref: refs/heads/other\n",
        )
        .unwrap();
        set_short_name(&root.join(".git/other-head-longname"), "HEAD");
        let r = Root::new(&root).unwrap();
        let (head, reads) = reads_during(|| head_of(&r, &data));
        report += &format!("head alias: {head:?} reads {reads:?}\n");
        if reads.iter().any(|rel| rel.contains("other-head-longname"))
            || !matches!(&head, Err(crate::confine::ReadError::Refused(reason)) if reason.as_str() == "short_name")
        {
            failures.push("head alias");
        }

        // info alias: no literal .git/info; another directory in .git carries the short name INFO.
        let (root, _) = case("info-alias");
        std::fs::create_dir_all(root.join(".git/info-longname")).unwrap();
        std::fs::write(root.join(".git/info-longname/exclude"), "x.toy\n").unwrap();
        set_short_name(&root.join(".git/info-longname"), "INFO");
        let r = Root::new(&root).unwrap();
        let ((text, admitted), reads) = reads_during(|| {
            let mut rules = Rules::new(&r);
            (
                rules.exclude_text().map(|t| t.map(str::to_owned)),
                rules.admit("x.toy"),
            )
        });
        report += &format!("info alias: {text:?} {admitted:?} reads {reads:?}\n");
        if reads.iter().any(|rel| rel.contains("info-longname"))
            || text != Some(None)
            || admitted != Admission::Admitted
        {
            failures.push("info alias");
        }

        // .git/info as a junction to a directory holding an exclude file.
        let (root, _) = case("info-junction");
        let outside = base.join("info-junction").join("elsewhere");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("exclude"), "x.toy\n").unwrap();
        junction(&root.join(".git").join("info"), &outside);
        let r = Root::new(&root).unwrap();
        let (admitted, reads) = reads_during(|| Rules::new(&r).admit("x.toy"));
        report += &format!("info junction: {admitted:?} reads {reads:?}\n");
        if reads.iter().any(|rel| rel.contains("exclude")) {
            failures.push("info junction");
        }

        // An offline root .gitignore and an offline HEAD.
        let (root, data) = case("offline");
        std::fs::write(root.join(".gitignore"), "x.toy\n").unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        set_attributes(&root.join(".gitignore"), 0x1000);
        set_attributes(&root.join(".git/HEAD"), 0x1000);
        let r = Root::new(&root).unwrap();
        let ((admitted, head), reads) =
            reads_during(|| (Rules::new(&r).admit("x.toy"), head_of(&r, &data)));
        report += &format!("offline: {admitted:?} {head:?} reads {reads:?}\n");
        if reads
            .iter()
            .any(|rel| rel.ends_with(".gitignore") || rel.ends_with("HEAD"))
            || matches!(head, Ok(Some(_)))
        {
            failures.push("offline");
        }

        // An exclusively locked root .gitignore and HEAD.
        let (root, data) = case("locked");
        std::fs::write(root.join(".gitignore"), "x.toy\n").unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        let lock = |path: std::path::PathBuf| {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::File::options()
                .read(true)
                .share_mode(0)
                .open(path)
                .unwrap()
        };
        let held = (lock(root.join(".gitignore")), lock(root.join(".git/HEAD")));
        let r = Root::new(&root).unwrap();
        let ((admitted, head), reads) =
            reads_during(|| (Rules::new(&r).admit("x.toy"), head_of(&r, &data)));
        drop(held);
        report += &format!("locked: {admitted:?} {head:?} reads {reads:?}\n");
        if reads
            .iter()
            .any(|rel| rel.ends_with(".gitignore") || rel.ends_with("HEAD"))
            || !matches!(head, Err(crate::confine::ReadError::Io(_)))
        {
            failures.push("locked");
        }

        evidence(&base, &report);
        println!("{report}");
        assert!(
            failures.is_empty(),
            "read or mistyped: {failures:?}\n{report}"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Review 58 F2 (positive control): literal control files keep their bytes once control reads are bound to their
    /// identity: a readable `.git/HEAD` yields its text, `.git/info/exclude` rules apply, and root and nested
    /// `.gitignore` files load and apply.
    #[test]
    fn revision15_literal_control_reads_keep_their_bytes() {
        let base = temp_fixture("literal-control");
        let (root, data) = (base.join("root"), base.join("data"));
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(root.join(".git/info/exclude"), "excluded.toy\n").unwrap();
        std::fs::write(root.join(".gitignore"), "rooted.toy\n").unwrap();
        std::fs::write(root.join("sub/.gitignore"), "nested.toy\n").unwrap();
        for file in [
            "excluded.toy",
            "rooted.toy",
            "kept.toy",
            "sub/nested.toy",
            "sub/kept.toy",
        ] {
            std::fs::write(root.join(file), "def x\n").unwrap();
        }
        let r = Root::new(&root).unwrap();
        let (outcome, reads) = reads_during(|| {
            let mut rules = Rules::new(&r);
            let admissions: Vec<(&str, Admission)> = [
                "excluded.toy",
                "rooted.toy",
                "kept.toy",
                "sub/nested.toy",
                "sub/kept.toy",
            ]
            .into_iter()
            .map(|rel| (rel, rules.admit(rel)))
            .collect();
            (
                head_of(&r, &data).ok().flatten(),
                rules.exclude_text().map(|t| t.map(str::to_owned)),
                admissions,
            )
        });
        let report = format!("{outcome:?}\nreads {reads:?}\n");
        evidence(&base, &report);
        let (head, exclude, admissions) = outcome;
        assert_eq!(head.as_deref(), Some("ref: refs/heads/main"), "{report}");
        assert_eq!(exclude, Some(Some("excluded.toy\n".into())), "{report}");
        assert_eq!(
            admissions,
            [
                ("excluded.toy", Admission::Ignored),
                ("rooted.toy", Admission::Ignored),
                ("kept.toy", Admission::Admitted),
                ("sub/nested.toy", Admission::Ignored),
                ("sub/kept.toy", Admission::Admitted),
            ],
            "{report}"
        );
        std::fs::remove_dir_all(&base).unwrap();
    }
}
