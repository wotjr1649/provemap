//! TypeScript module resolution over the index (docs/architecture.md §3, "Confined filesystem access"): `oxc_resolver`
//! runs its TypeScript (`moduleResolution: bundler`) algorithm over [IndexFs], a file system that answers from the
//! indexed paths and the stored text of `package.json` and `tsconfig` files, under a virtual root. Nothing reads the
//! disk. Absolute, UNC and device specifiers, and `tsconfig` `extends`, `baseUrl` and `paths` values that are
//! absolute or leave the root, are `outside_root`; a module found under `node_modules` is `external`. Which config
//! governs a file is [Modules::governing].

use crate::confine::check_component;
use crate::model::Reason;
use oxc_resolver::{
    FileMetadata, FileSystem, ResolveError, ResolveOptions, ResolverGeneric, TsconfigDiscovery,
    TsconfigOptions, TsconfigReferences,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// The virtual directory the index's root-relative paths live under.
fn vroot() -> &'static Path {
    if cfg!(windows) {
        Path::new(r"Z:\provemap-index")
    } else {
        Path::new("/provemap-index")
    }
}

/// The virtual absolute path of a root-relative path.
pub(super) fn abs(rel: &str) -> PathBuf {
    let mut p = vroot().to_path_buf();
    for seg in rel.split('/').filter(|s| !s.is_empty()) {
        p.push(seg);
    }
    p
}

/// A file system of the indexed paths: files, the directories above them, and the text of the resolution inputs.
/// Every path outside the virtual root, every `.`, `..`, UNC, device, reserved, stream or trailing-dot form, and
/// every name the index does not hold is not found; there are no links.
#[derive(Clone, Default)]
pub struct IndexFs {
    files: Arc<BTreeSet<String>>,
    dirs: Arc<BTreeSet<String>>,
    texts: Arc<HashMap<String, String>>,
    /// Files and directories by their path with ASCII letters in lower case (Unicode case folding would match, for
    /// one, the KELVIN SIGN with `k`).
    folded: Arc<BTreeMap<String, Vec<String>>>,
}

impl IndexFs {
    /// `files`: root-relative paths; `texts`: the text of those a resolver may read.
    pub fn new(files: impl IntoIterator<Item = String>, texts: HashMap<String, String>) -> IndexFs {
        let files: BTreeSet<String> = files.into_iter().collect();
        let mut dirs = BTreeSet::new();
        for f in &files {
            let mut d = f.as_str();
            while let Some((up, _)) = d.rsplit_once('/') {
                dirs.insert(up.to_string());
                d = up;
            }
        }
        let mut folded: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for p in files.iter().chain(dirs.iter()) {
            folded
                .entry(p.to_ascii_lowercase())
                .or_default()
                .push(p.clone());
        }
        IndexFs {
            files: Arc::new(files),
            dirs: Arc::new(dirs),
            texts: Arc::new(texts),
            folded: Arc::new(folded),
        }
    }

    /// The indexed spelling of a root-relative path: the path itself, or on Windows, whose file systems ignore case,
    /// the one indexed path that differs from it only in the case of ASCII letters (none when several do).
    pub fn spelling(&self, rel: &str) -> Option<String> {
        if rel.is_empty() || self.files.contains(rel) || self.dirs.contains(rel) {
            return Some(rel.to_string());
        }
        if !cfg!(windows) {
            return None;
        }
        match self
            .folded
            .get(&rel.to_ascii_lowercase())
            .map(Vec::as_slice)
        {
            Some([one]) => Some(one.clone()),
            _ => None,
        }
    }

    /// Whether an indexed path differs only in case from `base` or from a name extending it (`base.ts`,
    /// `base/index.ts`).
    fn case_differs(&self, base: &str) -> bool {
        let lower = base.to_ascii_lowercase();
        self.folded
            .range(lower.clone()..)
            .take_while(|(k, _)| k.starts_with(&lower))
            .any(|(k, v)| {
                let rest = &k[lower.len()..];
                (rest.is_empty() || rest.starts_with(['.', '/']))
                    && v.iter().any(|p| !p.starts_with(base))
            })
    }

    pub fn contains(&self, rel: &str) -> bool {
        self.files.contains(rel)
    }

    /// The root-relative path of a virtual path, refused unless it is a plain path below the virtual root whose
    /// components pass the confinement syntax rules (architecture §10).
    pub fn rel(path: &Path) -> io::Result<String> {
        let refused = || io::Error::new(io::ErrorKind::NotFound, "outside the indexed root");
        let rest = path.strip_prefix(vroot()).map_err(|_| refused())?;
        // `Path::components` drops inner `.` components: refuse them from the text
        if rest
            .to_str()
            .ok_or_else(refused)?
            .split(['/', '\\'])
            .any(|s| s == ".")
        {
            return Err(refused());
        }
        let mut out: Vec<&str> = vec![];
        for c in rest.components() {
            match c {
                Component::Normal(s) => {
                    let s = s.to_str().ok_or_else(refused)?;
                    check_component(s).map_err(|_| refused())?;
                    out.push(s);
                }
                _ => return Err(refused()),
            }
        }
        Ok(out.join("/"))
    }

    fn kind(&self, path: &Path) -> io::Result<FileMetadata> {
        let rel = self
            .spelling(&IndexFs::rel(path)?)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not indexed"))?;
        if self.files.contains(&rel) {
            Ok(FileMetadata::new(true, false, false))
        } else {
            Ok(FileMetadata::new(false, true, false))
        }
    }
}

impl FileSystem for IndexFs {
    fn new() -> Self {
        IndexFs::default()
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.read_to_string(path).map(String::into_bytes)
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        let rel = self
            .spelling(&IndexFs::rel(path)?)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not indexed"))?;
        let text = self
            .texts
            .get(&rel)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no stored text"))?;
        Ok(IndexFs::served(text))
    }

    fn metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        self.kind(path)
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        self.kind(path)
    }

    fn read_link(&self, path: &Path) -> Result<PathBuf, ResolveError> {
        Err(ResolveError::from(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("not a link: {}", path.display()),
        )))
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        self.kind(path)?;
        Ok(path.to_path_buf())
    }
}

/// Where a `tsconfig` `extends` value leads, as tsc looks it up.
#[derive(Debug, PartialEq, Eq)]
enum Extended {
    /// An indexed config whose text is held.
    Config(String),
    /// No indexed file with held text: not a JSON object, past the size bound, or not indexed. tsc skips an entry no
    /// file has, but one the walk ignores (`.gitignore`, built-in names) may exist and be read, and the index cannot
    /// tell the two apart, so this costs recall where tsc would skip.
    Unread,
    /// Absolute, leaving the root, or a package's config (under `node_modules`).
    Outside,
}

impl IndexFs {
    /// tsc's lookup of an `extends` value written in a config in `dir`: a path starting with `./` or `../` (with
    /// `.json` added when no file has it as written), else a package.
    fn extended(&self, dir: &str, value: &str) -> Extended {
        let v = value.replace('\\', "/");
        if outside_root_specifier(value) || !(v.starts_with("./") || v.starts_with("../")) {
            return Extended::Outside;
        }
        let Some(t) = join_inside(dir, &v) else {
            return Extended::Outside;
        };
        let file = |p: &str| self.spelling(p).filter(|s| self.files.contains(s));
        let found = file(&t).or_else(|| {
            (!t.ends_with(".json"))
                .then(|| file(&format!("{t}.json")))
                .flatten()
        });
        match found {
            Some(s) if self.texts.contains_key(&s) => Extended::Config(s),
            _ => Extended::Unread,
        }
    }

    /// A config as `oxc_resolver` reads it: without `compilerOptions.baseUrl`, which TypeScript 7 (the oracle's
    /// version) no longer reads.
    fn served(text: &str) -> String {
        let Some(mut json) = parse_jsonc(text) else {
            return text.to_string();
        };
        match json
            .get_mut("compilerOptions")
            .and_then(|o| o.as_object_mut())
            .and_then(|o| o.remove("baseUrl"))
        {
            Some(_) => json.to_string(),
            None => text.to_string(),
        }
    }
}

/// An absolute, UNC, device or `file:` specifier (or `tsconfig` value): never followed, `outside_root`.
pub fn outside_root_specifier(s: &str) -> bool {
    let b = s.as_bytes();
    s.starts_with('/')
        || s.starts_with('\\')
        || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        || s.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("file:"))
}

/// A bare specifier names a package (or a `paths` entry); relative ones start with `.`.
fn bare(spec: &str) -> bool {
    !spec.starts_with('.')
}

/// `dir` joined with a relative value, or none when it leaves the root.
fn join_inside(dir: &str, value: &str) -> Option<String> {
    let mut segs: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for s in value.split(['/', '\\']) {
        match s {
            "" | "." => {}
            ".." => {
                segs.pop()?;
            }
            s => segs.push(s),
        }
    }
    Some(segs.join("/"))
}

fn dir_of(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(d, _)| d)
}

/// JSON with comments and trailing commas, as `tsconfig` files are written, read as JSON.
pub(super) fn parse_jsonc(text: &str) -> Option<serde_json::Value> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => {
                for n in chars.by_ref() {
                    if n == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for n in chars.by_ref() {
                    if last == '*' && n == '/' {
                        break;
                    }
                    last = n;
                }
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    // trailing commas before a closing bracket
    let mut cleaned = String::with_capacity(out.len());
    let bytes: Vec<char> = out.chars().collect();
    let mut in_string = false;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if in_string {
            cleaned.push(c);
            if c == '\\' && i + 1 < bytes.len() {
                cleaned.push(bytes[i + 1]);
                i += 1;
            } else if c == '"' {
                in_string = false;
            }
        } else if c == '"' {
            in_string = true;
            cleaned.push(c);
        } else if c == ',' {
            let next = bytes[i + 1..].iter().find(|x| !x.is_whitespace());
            if !matches!(next, Some('}' | ']')) {
                cleaned.push(c);
            }
        } else {
            cleaned.push(c);
        }
        i += 1;
    }
    let cleaned = cleaned.trim_start_matches('\u{feff}');
    serde_json::from_str(cleaned).ok()
}

/// What a config and the configs it extends say about the files it holds, with tsc's inheritance (a value in a config
/// replaces the ones it extends; a later `extends` entry replaces an earlier one): `files`, `include` and `exclude`
/// entries and `outDir`/`declarationDir` as root-relative paths, `None` for one provemap cannot evaluate. References
/// are the config's own, as tsc does not inherit them.
#[derive(Debug, Default)]
struct Conf {
    files: Option<Vec<Option<String>>>,
    include: Option<Vec<Option<String>>>,
    exclude: Option<Vec<Option<String>>>,
    out: [Option<Option<String>>; 2],
    references: Vec<Option<String>>,
}

/// A `files`, `include`, `exclude`, `outDir` or reference value written in a config in `dir`, as a root-relative
/// path; `None` when it is absolute, leaves the root, uses `${configDir}` or has `..` after `**`.
fn config_path(dir: &str, value: &str) -> Option<String> {
    let segs: Vec<&str> = value.split(['/', '\\']).collect();
    if outside_root_specifier(value)
        || value.contains("${")
        || segs
            .iter()
            .position(|s| *s == "**")
            .is_some_and(|i| segs[i..].contains(&".."))
    {
        return None;
    }
    join_inside(dir, value)
}

/// Whether a root-relative path matches a `tsconfig` `include` (or, `include` false, `exclude`) pattern, as tsc's
/// matcher does: a last component without `.`, `*` or `?` names a directory (`dir/**/*`); `*` and `?` stay
/// within a component; for `include`, `**` passes no directory whose name starts with `.`, a component starting
/// with `*` or `?` matches no name starting with `.` (but `*` may match nothing), a wildcard component never
/// matches `node_modules`, `bower_components` or `jspm_packages`, and a pattern ending in `**` matches nothing;
/// an `exclude` pattern also matches everything below what it matches. Both are folded to lower case on Windows.
fn glob(pattern: &str, path: &str, include: bool) -> bool {
    let fold = |s: &str| {
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s.to_string()
        }
    };
    let (pattern, path) = (fold(pattern), fold(path));
    let mut p: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    if p.last().is_some_and(|l| !l.contains(['.', '*', '?'])) {
        p.extend(["**", "*"]);
    }
    if include && p.last() == Some(&"**") {
        return false;
    }
    let s: Vec<&str> = path.split('/').collect();
    glob_walk(&p, &s, include)
}

const IMPLICIT_EXCLUDE: [&str; 3] = ["node_modules", "bower_components", "jspm_packages"];

fn glob_walk(p: &[&str], s: &[&str], include: bool) -> bool {
    match p.split_first() {
        None => s.is_empty() || !include,
        Some((&"**", rest)) => {
            glob_walk(rest, s, include)
                || (!s.is_empty()
                    && (!include
                        || (s.len() > 1
                            && !s[0].starts_with('.')
                            && !IMPLICIT_EXCLUDE.contains(&s[0])))
                    && glob_walk(p, &s[1..], include))
        }
        Some((c, rest)) => {
            !s.is_empty() && glob_name(c, s[0], include) && glob_walk(rest, &s[1..], include)
        }
    }
}

fn glob_name(c: &str, name: &str, include: bool) -> bool {
    if include && c.contains(['*', '?']) && IMPLICIT_EXCLUDE.contains(&name) {
        return false;
    }
    let c: Vec<char> = c.chars().collect();
    let n: Vec<char> = name.chars().collect();
    if include && n.first() == Some(&'.') {
        match c.first() {
            Some('?') => return false,
            Some('*') => return wildcard(&c[1..], &n),
            _ => {}
        }
    }
    wildcard(&c, &n)
}

fn wildcard(p: &[char], s: &[char]) -> bool {
    match p.split_first() {
        None => s.is_empty(),
        Some(('*', rest)) => (0..=s.len()).any(|i| wildcard(rest, &s[i..])),
        Some(('?', rest)) => !s.is_empty() && wildcard(rest, &s[1..]),
        Some((c, rest)) => s.first() == Some(c) && wildcard(rest, &s[1..]),
    }
}

/// Module resolution for one graph state: a resolver per governing config, and every answer kept.
pub(super) struct Modules {
    fs: IndexFs,
    resolvers: HashMap<Option<String>, ResolverGeneric<IndexFs>>,
    answers: HashMap<(String, String), Result<String, Reason>>,
    confs: HashMap<String, Result<Arc<Conf>, Reason>>,
    governs: HashMap<String, Result<Option<String>, Reason>>,
}

impl Modules {
    pub fn new(fs: IndexFs) -> Modules {
        Modules {
            fs,
            resolvers: HashMap::new(),
            answers: HashMap::new(),
            confs: HashMap::new(),
            governs: HashMap::new(),
        }
    }

    /// The nearest config above a file: `tsconfig.json`, else `jsconfig.json`, in each directory up to the root.
    fn nearest(&self, file: &str) -> Option<String> {
        let mut d = dir_of(file);
        loop {
            for n in ["tsconfig.json", "jsconfig.json"] {
                let c = if d.is_empty() {
                    n.to_string()
                } else {
                    format!("{d}/{n}")
                };
                if let Some(c) = self
                    .fs
                    .spelling(&c)
                    .filter(|c| self.fs.texts.contains_key(c))
                {
                    return Some(c);
                }
            }
            if d.is_empty() {
                return None;
            }
            d = dir_of(d);
        }
    }

    /// The config whose options govern a file's specifiers, as tsc's language service (7.0.2) picks it: the one
    /// config that the nearest config's project references reach, directly or not, and that includes the file (it
    /// holds the file even when the nearest includes it too), else the nearest when it includes the file; none when
    /// no config is above the file (tsc's inferred project, whose resolution is the same `bundler` resolution).
    /// `cfg_unknown` otherwise: the nearest may still hold the file through an import, and tsc may look further up.
    // shortcut: a file no config above it includes is not proven, though tsc may find it in the nearest project's
    // imports or an ancestor config; follow imports when a corpus shows such files matter.
    fn governing(&mut self, file: &str) -> Result<Option<String>, Reason> {
        if let Some(g) = self.governs.get(file) {
            return g.clone();
        }
        let g = match self.nearest(file) {
            None => Ok(None),
            Some(near) => self.load(&near).and_then(|conf| {
                let refs = self.referenced(&near, file)?;
                match refs.as_slice() {
                    [one] => Ok(Some(one.clone())),
                    [] if self.includes(&conf, &near, file) == Some(true) => Ok(Some(near)),
                    _ => Err(Reason::CfgUnknown),
                }
            }),
        };
        self.governs.insert(file.to_string(), g.clone());
        g
    }

    /// The configs a config's project references reach, directly or not, that include a file (a reference to a
    /// directory names its `tsconfig.json`; one no file has is skipped, as tsc does); `cfg_unknown` when one cannot
    /// be read or evaluated.
    fn referenced(&mut self, config: &str, file: &str) -> Result<Vec<String>, Reason> {
        let mut seen = std::collections::HashSet::from([config.to_string()]);
        let mut todo = vec![config.to_string()];
        let mut out = vec![];
        while let Some(c) = todo.pop() {
            let conf = self.load(&c).map_err(|_| Reason::CfgUnknown)?;
            for r in &conf.references {
                let r = r.as_ref().ok_or(Reason::CfgUnknown)?;
                let r = if r.ends_with(".json") {
                    r.clone()
                } else if r.is_empty() {
                    "tsconfig.json".to_string()
                } else {
                    format!("{r}/tsconfig.json")
                };
                let Some(r) = self.fs.spelling(&r).filter(|r| self.fs.files.contains(r)) else {
                    continue;
                };
                if !seen.insert(r.clone()) {
                    continue;
                }
                if seen.len() > 64 {
                    return Err(Reason::CfgUnknown);
                }
                let rc = self.load(&r).map_err(|_| Reason::CfgUnknown)?;
                match self.includes(&rc, &r, file) {
                    None => return Err(Reason::CfgUnknown),
                    Some(true) => out.push(r.clone()),
                    Some(false) => {}
                }
                todo.push(r);
            }
        }
        Ok(out)
    }

    /// Whether a config's `files`, `include` and `exclude` hold a file, as tsc reads them (`include` defaults to
    /// `**/*` beside the config when neither `files` nor `include` is given; `exclude` applies to `include` only
    /// and defaults to `outDir` and `declarationDir`); `None` when provemap cannot tell.
    fn includes(&self, conf: &Conf, config: &str, file: &str) -> Option<bool> {
        let same = |p: &str| {
            if cfg!(windows) {
                p.to_lowercase() == file.to_lowercase()
            } else {
                p == file
            }
        };
        for p in conf.files.iter().flatten() {
            if same(p.as_ref()?) {
                return Some(true);
            }
        }
        let default = [Some(join_inside(dir_of(config), "**/*")?)];
        let include: &[Option<String>] = match (&conf.files, &conf.include) {
            (_, Some(i)) => i,
            (None, None) => &default,
            (Some(_), None) => &[],
        };
        let mut hit = false;
        for p in include {
            let p = p.as_ref()?;
            if p.is_empty() {
                // the root itself, whose own name decides whether tsc reads it as a directory
                return None;
            }
            hit |= glob(p, file, true);
        }
        if !hit {
            return Some(false);
        }
        let exclude: Vec<Option<String>> = match &conf.exclude {
            Some(e) => e.clone(),
            None => conf.out.iter().flatten().cloned().collect(),
        };
        for p in exclude {
            if glob(&p?, file, false) {
                return Some(false);
            }
        }
        // tsc drops a matched file beside one of a higher-priority extension (`a.tsx` or `a.d.ts` beside `a.ts`)
        for g in [
            &[".ts", ".tsx", ".d.ts"][..],
            &[".cts", ".d.cts"],
            &[".mts", ".d.mts"],
        ] {
            if let Some(i) = (0..g.len()).rev().find(|&i| file.ends_with(g[i])) {
                let stem = &file[..file.len() - g[i].len()];
                if g[..i]
                    .iter()
                    .any(|e| self.fs.spelling(&format!("{stem}{e}")).is_some())
                {
                    return None;
                }
                break;
            }
        }
        Some(true)
    }

    /// A config read with the configs it extends; `outside_root` when one of them has an `extends`, `baseUrl` or
    /// `paths` value that is absolute or leaves the root or extends a package (whose config lies in `node_modules`,
    /// which is never indexed), `parse_error` when one is not a JSON object provemap reads, has `extends` of
    /// another type, or extends itself through others (tsc 7.0.2 answers nothing then).
    fn load(&mut self, config: &str) -> Result<Arc<Conf>, Reason> {
        if let Some(c) = self.confs.get(config) {
            return c.clone();
        }
        // a cycle finds this while the config is read
        self.confs
            .insert(config.to_string(), Err(Reason::ParseError));
        let c = self.read_conf(config).map(Arc::new);
        self.confs.insert(config.to_string(), c.clone());
        c
    }

    fn read_conf(&mut self, config: &str) -> Result<Conf, Reason> {
        let json = self
            .fs
            .texts
            .get(config)
            .and_then(|t| parse_jsonc(t))
            .filter(|j| j.is_object())
            .ok_or(Reason::ParseError)?;
        let dir = dir_of(config).to_string();
        let opts = json.get("compilerOptions");
        let base = opts.and_then(|o| o.get("baseUrl")).and_then(|v| v.as_str());
        if let Some(b) = base
            && (outside_root_specifier(b) || join_inside(&dir, b).is_none())
        {
            return Err(Reason::OutsideRoot);
        }
        let paths_base = base
            .and_then(|b| join_inside(&dir, b))
            .unwrap_or_else(|| dir.clone());
        if let Some(paths) = opts
            .and_then(|o| o.get("paths"))
            .and_then(|p| p.as_object())
        {
            for targets in paths.values() {
                for t in targets
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|t| t.as_str())
                {
                    if outside_root_specifier(t) || join_inside(&paths_base, t).is_none() {
                        return Err(Reason::OutsideRoot);
                    }
                }
            }
        }
        let extends: Vec<&serde_json::Value> = match json.get("extends") {
            None | Some(serde_json::Value::Null) => vec![],
            Some(serde_json::Value::Array(a)) => a.iter().collect(),
            Some(e) => vec![e],
        };
        let mut conf = Conf::default();
        for e in extends {
            let e = e.as_str().ok_or(Reason::ParseError)?;
            match self.fs.extended(&dir, e) {
                Extended::Outside => return Err(Reason::OutsideRoot),
                Extended::Unread => return Err(Reason::ParseError),
                Extended::Config(t) => {
                    let b = self.load(&t)?;
                    for (mine, theirs) in [
                        (&mut conf.files, &b.files),
                        (&mut conf.include, &b.include),
                        (&mut conf.exclude, &b.exclude),
                    ] {
                        if theirs.is_some() {
                            mine.clone_from(theirs);
                        }
                    }
                    for (mine, theirs) in conf.out.iter_mut().zip(&b.out) {
                        if theirs.is_some() {
                            mine.clone_from(theirs);
                        }
                    }
                }
            }
        }
        let list = |v: &serde_json::Value| match v {
            serde_json::Value::Array(a) => a
                .iter()
                .map(|s| s.as_str().and_then(|s| config_path(&dir, s)))
                .collect(),
            _ => vec![None],
        };
        for (key, mine) in [
            ("files", &mut conf.files),
            ("include", &mut conf.include),
            ("exclude", &mut conf.exclude),
        ] {
            if let Some(v) = json.get(key).filter(|v| !v.is_null()) {
                *mine = Some(list(v));
            }
        }
        for (key, mine) in ["outDir", "declarationDir"].into_iter().zip(&mut conf.out) {
            if let Some(v) = opts.and_then(|o| o.get(key)) {
                *mine = Some(v.as_str().and_then(|s| config_path(&dir, s)));
            }
        }
        if let Some(refs) = json.get("references") {
            conf.references = match refs.as_array() {
                Some(a) => a
                    .iter()
                    .map(|r| {
                        r.get("path")
                            .and_then(|p| p.as_str())
                            .and_then(|p| config_path(&dir, p))
                    })
                    .collect(),
                None => vec![None],
            };
        }
        Ok(conf)
    }

    /// The root-relative path of the file a specifier written in `from` names, or why there is none.
    pub fn resolve(&mut self, from: &str, spec: &str) -> Result<String, Reason> {
        let key = (from.to_string(), spec.to_string());
        if let Some(a) = self.answers.get(&key) {
            return a.clone();
        }
        let a = self.answer(from, spec);
        self.answers.insert(key, a.clone());
        a
    }

    fn answer(&mut self, from: &str, spec: &str) -> Result<String, Reason> {
        if spec.is_empty() {
            return Err(Reason::NoSuchTarget);
        }
        if outside_root_specifier(spec) {
            return Err(Reason::OutsideRoot);
        }
        let config = match self.governing(from) {
            Ok(c) => c,
            // what the config says may be what this specifier names
            Err(why) if bare(spec) => return Err(why),
            // relative specifiers do not read the config
            Err(_) => None,
        };
        let result = match self.run(config.clone(), from, spec) {
            Err(e) if config.is_some() && is_config_error(&e) => {
                if bare(spec) {
                    return Err(Reason::ParseError);
                }
                self.run(None, from, spec)
            }
            r => r,
        };
        match result {
            // the path as the specifier spells it: the indexed spelling names the file
            Ok(path) => match IndexFs::rel(&path).map(|r| self.fs.spelling(&r)) {
                Ok(Some(rel))
                    if rel
                        .split('/')
                        .any(|s| s.eq_ignore_ascii_case("node_modules")) =>
                {
                    Err(Reason::External)
                }
                Ok(Some(rel)) => Ok(rel),
                Ok(None) => Err(Reason::CaseMismatch),
                Err(_) => Err(Reason::OutsideRoot),
            },
            Err(_) if bare(spec) => Err(Reason::External),
            // a relative specifier spelled in another case than the indexed paths it may name (on Windows, than
            // several of them)
            Err(_) if join_inside(dir_of(from), spec).is_some_and(|b| self.fs.case_differs(&b)) => {
                Err(Reason::CaseMismatch)
            }
            Err(_) => Err(Reason::MissingFile),
        }
    }

    fn run(
        &mut self,
        config: Option<String>,
        from: &str,
        spec: &str,
    ) -> Result<PathBuf, ResolveError> {
        let fs = self.fs.clone();
        let resolver = self.resolvers.entry(config.clone()).or_insert_with(|| {
            let options = ResolveOptions {
                tsconfig: config.map(|c| {
                    TsconfigDiscovery::Manual(TsconfigOptions {
                        config_file: abs(&c),
                        references: TsconfigReferences::Disabled,
                    })
                }),
                node_path: false,
                symlinks: false,
                condition_names: vec!["types".into(), "import".into(), "default".into()],
                ..ResolveOptions::default()
            };
            ResolverGeneric::new_with_file_system(fs, options)
        });
        resolver.resolve_dts(abs(from), spec).map(|r| r.full_path())
    }
}

fn is_config_error(e: &ResolveError) -> bool {
    matches!(
        e,
        ResolveError::TsconfigNotFound(_)
            | ResolveError::TsconfigLoadFailed { .. }
            | ResolveError::TsconfigCircularExtend(_)
            | ResolveError::TsconfigSelfReference(_)
            | ResolveError::Json(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fs() -> IndexFs {
        let files = [
            "src/a.ts",
            "src/b/index.ts",
            "tsconfig.json",
            "package.json",
        ]
        .map(String::from);
        let mut texts = HashMap::new();
        texts.insert("tsconfig.json".to_string(), "{}".to_string());
        texts.insert("package.json".to_string(), "{\"name\": \"p\"}".to_string());
        IndexFs::new(files, texts)
    }

    /// Spec A10 for `oxc_resolver`'s file system: every rejected path form is refused, even when the index holds a
    /// file the platform would open under that name.
    #[test]
    fn the_index_file_system_refuses_every_rejected_path_form() {
        let fs = fs();
        let ok = abs("src/a.ts");
        assert!(fs.metadata(&ok).unwrap().is_file());
        assert!(fs.metadata(&abs("src/b")).unwrap().is_dir());
        assert_eq!(
            fs.read_to_string(&abs("package.json")).unwrap(),
            "{\"name\": \"p\"}"
        );
        let root = vroot().display().to_string();
        let sep = std::path::MAIN_SEPARATOR;
        let forms = [
            // UNC and device paths, and verbatim forms of local paths
            r"\\server\share\src\a.ts".to_string(),
            r"\\?\UNC\server\share\src\a.ts".to_string(),
            r"\\.\pipe\src\a.ts".to_string(),
            r"\\?\GLOBALROOT\Device\src\a.ts".to_string(),
            format!(r"\\?\{root}{sep}src{sep}a.ts"),
            format!(r"\\.\{root}{sep}src{sep}a.ts"),
            // absolute paths outside the virtual root, and the disk itself
            "C:\\Windows\\win.ini".to_string(),
            "/etc/passwd".to_string(),
            // parent and current components, also inside
            format!("{root}{sep}..{sep}provemap-index{sep}src{sep}a.ts"),
            format!("{root}{sep}src{sep}.{sep}a.ts"),
            // trailing dots and spaces, alternate data streams, reserved device names
            format!("{root}{sep}src{sep}a.ts."),
            format!("{root}{sep}src{sep}a.ts "),
            format!("{root}{sep}src{sep}a.ts:stream"),
            format!("{root}{sep}src{sep}a.ts::$DATA"),
            format!("{root}{sep}src{sep}CON.ts"),
            format!("{root}{sep}src{sep}nul"),
            format!("{root}{sep}src{sep}COM1.ts"),
            // an 8.3 alias of an indexed name
            format!("{root}{sep}src{sep}B~1{sep}index.ts"),
        ];
        for f in forms {
            let p = Path::new(&f);
            assert!(fs.metadata(p).is_err(), "metadata {f}");
            assert!(fs.symlink_metadata(p).is_err(), "symlink_metadata {f}");
            assert!(fs.read_to_string(p).is_err(), "read {f}");
            assert!(fs.canonicalize(p).is_err(), "canonicalize {f}");
        }
        // another case names the indexed file where file systems ignore case
        let other = format!("{root}{sep}SRC{sep}A.TS");
        assert_eq!(fs.metadata(Path::new(&other)).is_ok(), cfg!(windows));
        // nothing is a link
        assert!(!fs.symlink_metadata(&ok).unwrap().is_symlink());
        assert!(fs.read_link(&ok).is_err());
    }

    #[test]
    fn absolute_unc_and_device_specifiers_are_outside_the_root() {
        for s in [
            "/abs/a",
            "\\\\server\\share\\a",
            "\\\\?\\C:\\a",
            "\\\\.\\pipe\\a",
            "C:/x/a",
            "c:\\x",
            "file:///x/a",
        ] {
            assert!(outside_root_specifier(s), "{s}");
        }
        for s in ["./a", "../a", "pkg", "@scope/pkg", "#internal", "node:fs"] {
            assert!(!outside_root_specifier(s), "{s}");
        }
        let mut m = Modules::new(fs());
        for s in [
            "/src/a",
            "C:/src/a",
            "\\\\server\\share\\src\\a",
            "\\\\?\\Z:\\provemap-index\\src\\a.ts",
        ] {
            assert_eq!(
                m.resolve("src/b/index.ts", s),
                Err(Reason::OutsideRoot),
                "{s}"
            );
        }
        assert_eq!(m.resolve("src/b/index.ts", "../a"), Ok("src/a.ts".into()));
        assert_eq!(m.resolve("src/a.ts", "./b"), Ok("src/b/index.ts".into()));
        assert_eq!(m.resolve("src/a.ts", "./missing"), Err(Reason::MissingFile));
        assert_eq!(m.resolve("src/a.ts", "react"), Err(Reason::External));
    }

    /// On Windows a specifier names the one indexed path its spelling matches whatever the case; one that matches
    /// several only so, or (elsewhere) any only so, is `case_mismatch`.
    #[test]
    fn specifiers_spelled_in_another_case() {
        let files = ["lib/Util.ts", "src/Ab.ts", "src/aB.ts", "src/main.ts"].map(String::from);
        let mut m = Modules::new(IndexFs::new(files, HashMap::new()));
        let one = m.resolve("src/main.ts", "../LIB/util");
        if cfg!(windows) {
            assert_eq!(one, Ok("lib/Util.ts".into()));
        } else {
            assert_eq!(one, Err(Reason::CaseMismatch));
        }
        assert_eq!(m.resolve("src/main.ts", "./ab"), Err(Reason::CaseMismatch));
        assert_eq!(m.resolve("src/main.ts", "./Ab"), Ok("src/Ab.ts".into()));
        assert_eq!(
            m.resolve("src/main.ts", "./missing"),
            Err(Reason::MissingFile)
        );
    }

    /// TypeScript 7 dropped `baseUrl`: a bare specifier is not looked up under it.
    #[test]
    fn base_url_is_ignored_and_paths_are_relative_to_their_config() {
        let files = ["app/tsconfig.json", "app/a.ts", "app/lib/x.ts"].map(String::from);
        let mut texts = HashMap::new();
        texts.insert(
            "app/tsconfig.json".to_string(),
            r#"{"compilerOptions": {"baseUrl": ".", "paths": {"~/*": ["./*"]}}}"#.to_string(),
        );
        let mut m = Modules::new(IndexFs::new(files, texts));
        assert_eq!(m.resolve("app/a.ts", "lib/x"), Err(Reason::External));
        assert_eq!(m.resolve("app/a.ts", "~/lib/x"), Ok("app/lib/x.ts".into()));
    }

    #[test]
    fn tsconfig_values_outside_the_root_make_bare_specifiers_outside_root() {
        let files = [
            "src/a.ts",
            "lib/x.ts",
            "tsconfig.json",
            "base.json",
            "tsconfig.base.json",
        ]
        .map(String::from);
        for (text, outside) in [
            (
                r#"{"compilerOptions": {"paths": {"x": ["./lib/x.ts"]}}}"#,
                false,
            ),
            (
                r#"{"compilerOptions": {"paths": {"x": ["C:/elsewhere/x.ts"]}}}"#,
                true,
            ),
            (
                r#"{"compilerOptions": {"paths": {"x": ["/elsewhere/x.ts"]}}}"#,
                true,
            ),
            (
                r#"{"compilerOptions": {"paths": {"x": ["../../x.ts"]}}}"#,
                true,
            ),
            (
                r#"{"compilerOptions": {"baseUrl": "\\\\server\\share"}}"#,
                true,
            ),
            (r#"{"compilerOptions": {"baseUrl": ".."}}"#, true),
            (r#"{"extends": "C:/elsewhere/tsconfig.json"}"#, true),
            (r#"{"extends": ["./tsconfig.base.json"]}"#, true),
            (r#"{"extends": "./base.json"}"#, true),
            (r#"{"extends": "@tsconfig/node20/tsconfig.json"}"#, true),
            (
                r#"// comment
                {"compilerOptions": {/* c */ "paths": {"x": ["./lib/x.ts"],},},}"#,
                false,
            ),
        ] {
            let mut texts = HashMap::new();
            texts.insert("tsconfig.json".to_string(), text.to_string());
            texts.insert(
                "tsconfig.base.json".to_string(),
                r#"{"compilerOptions": {"baseUrl": "/"}}"#.to_string(),
            );
            texts.insert(
                "base.json".to_string(),
                r#"{"compilerOptions": {"paths": {"x": ["../outside/x.ts"]}}}"#.to_string(),
            );
            let mut m = Modules::new(IndexFs::new(files.clone(), texts));
            let got = m.resolve("src/a.ts", "x");
            if outside {
                assert_eq!(got, Err(Reason::OutsideRoot), "{text}");
            } else {
                assert_eq!(got, Ok("lib/x.ts".into()), "{text}");
            }
            // relative specifiers do not depend on paths
            assert_eq!(
                m.resolve("src/a.ts", "../lib/x"),
                Ok("lib/x.ts".into()),
                "{text}"
            );
        }
    }
    /// An `extends` entry provemap cannot read (not indexed, which may be ignored rather than missing, or not a JSON
    /// object), of another type, or in a cycle leaves bare specifiers not proven; an indexed one is followed.
    #[test]
    fn unreadable_extends_entries_leave_bare_specifiers_not_proven() {
        let files = [
            "src/a.ts",
            "lib/x.ts",
            "tsconfig.json",
            "base.json",
            "list.json",
        ]
        .map(String::from);
        let paths = r#""compilerOptions": {"paths": {"x": ["./lib/x.ts"]}}"#;
        for (text, want) in [
            (
                r#"{"extends": "./base"}"#.to_string(),
                Ok("lib/x.ts".to_string()),
            ),
            (
                format!(r#"{{"extends": "./missing.json", {paths}}}"#),
                Err(Reason::ParseError),
            ),
            (
                r#"{"extends": ["./missing", "./base.json"]}"#.to_string(),
                Err(Reason::ParseError),
            ),
            (
                format!(r#"{{"extends": "./dist/tsconfig.json", {paths}}}"#),
                Err(Reason::ParseError),
            ),
            (
                format!(r#"{{"extends": "./list.json", {paths}}}"#),
                Err(Reason::ParseError),
            ),
            (
                format!(r#"{{"extends": 1, {paths}}}"#),
                Err(Reason::ParseError),
            ),
            (
                format!(r#"{{"extends": "./tsconfig.json", {paths}}}"#),
                Err(Reason::ParseError),
            ),
            (
                format!(r#"{{{paths} "include": []}}"#),
                Err(Reason::ParseError),
            ),
        ] {
            let mut texts = HashMap::new();
            texts.insert("tsconfig.json".to_string(), text.clone());
            texts.insert("base.json".to_string(), format!("{{{paths}}}"));
            let mut m = Modules::new(IndexFs::new(files.clone(), texts));
            assert_eq!(m.resolve("src/a.ts", "x"), want, "{text}");
            assert_eq!(
                m.resolve("src/a.ts", "../lib/x"),
                Ok("lib/x.ts".into()),
                "{text}"
            );
        }
    }

    #[test]
    fn include_and_exclude_patterns_follow_tsc() {
        for (pattern, path, include, want) in [
            ("src", "src/a/b.ts", true, true),
            ("src/*.ts", "src/a.ts", true, true),
            ("src/*.ts", "src/a/b.ts", true, false),
            ("**/*", ".hidden/a.ts", true, false),
            ("**/*", "a/.hidden/a.ts", true, false),
            ("**/*", ".a.ts", true, false),
            ("*.ts", ".ts", true, true),
            ("?a.ts", ".a.ts", true, false),
            (".hidden/*", ".hidden/a.ts", true, true),
            ("**/*", "bower_components/a.ts", true, false),
            ("bower_components/*", "bower_components/a.ts", true, true),
            ("src/**", "src/a.ts", true, false),
            ("src/*.tsx", "src/a.ts", true, false),
            ("src/**/*.ts", "src/a.ts", true, true),
            ("gen", "gen/a/b.ts", false, true),
            ("gen/*", "gen/a/b.ts", false, true),
            ("**/*.test.ts", ".x/a.test.ts", false, true),
            ("src/**", "src/a.ts", false, true),
            ("", "a/b.ts", false, true),
        ] {
            assert_eq!(
                glob(pattern, path, include),
                want,
                "{pattern} {path} {include}"
            );
        }
        assert_eq!(glob("SRC/*.ts", "src/a.ts", true), cfg!(windows));
    }
}
