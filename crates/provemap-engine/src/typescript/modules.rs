//! TypeScript module resolution over the index (docs/architecture.md `3, "Confined filesystem access"): `oxc_resolver`
//! runs its TypeScript (`moduleResolution: bundler`) algorithm, with the conditions the governing config's module
//! options choose, over [IndexFs], a file system that answers from the indexed paths and the stored text of
//! `package.json` and `tsconfig` files, under a virtual root; ESM imports under `node16`/`nodenext`, which need
//! extensions, are decided here ([Modules::esm]), and options it does not model leave specifiers `cfg_unknown`
//! ([Modules::mode]). Nothing reads the disk. Absolute, UNC and device specifiers, and `tsconfig` `extends`, `baseUrl` and `paths` values that are
//! absolute or leave the root, are `outside_root`; a module found under `node_modules` is `external`. Which config
//! governs a file is [Modules::governing].

use crate::confine::check_component;
use crate::index::Foreign;
use crate::model::Reason;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use oxc_resolver::{
    FileMetadata, FileSystem, ResolveError, ResolveOptions, ResolverGeneric, TsconfigDiscovery,
    TsconfigOptions, TsconfigReferences,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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

/// A path as the file system compares it (ASCII letters folded on Windows).
fn fold(path: &str) -> String {
    if cfg!(windows) {
        crate::confine::fold_case(path)
    } else {
        path.to_string()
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
    walk: Arc<Walk>,
    /// Which paths another partition owns (mixed indexing): they are not in `files`, and each one may exist
    /// ([IndexFs::is_foreign]). `None` for a graph of TypeScript alone.
    foreign: Option<Foreign>,
}

/// What the walk hides from the index ([IndexFs::may_exist]).
#[derive(Clone, Default)]
struct Walk {
    /// Skipped paths that resolution may probe, [fold]ed.
    skipped: HashSet<String>,
    /// `.git/info/exclude`: `Some(None)` when it was not read.
    exclude: Option<Option<Gitignore>>,
    /// Each indexed `.gitignore` by its [fold]ed directory: `None` when its text is not held (it may ignore anything).
    ignores: HashMap<String, Option<Gitignore>>,
    /// The ambient module names each `node_modules` directory inside the root may contribute (`packages` in
    /// `walk_inputs`): `None` when they are unknown.
    packages: Vec<Option<HashSet<String>>>,
}

/// The rules of an ignore file in `dir` as the walk reads them. The walk matches the names on disk, which a probe
/// spells as written: on Windows any case may be the one on disk, so the rules match in any case there.
fn matcher(dir: &str, text: &str) -> Option<Gitignore> {
    let mut b = GitignoreBuilder::new(abs(dir));
    b.case_insensitive(cfg!(windows)).ok()?;
    for line in text.lines() {
        // an invalid pattern is skipped, as git does
        let _ = b.add_line(None, line);
    }
    b.build().ok()
}

/// What `IndexFs` serves for a [phantom](IndexFs::phantom) file's text: not JSON, so a `package.json` read stops
/// the resolution.
const PHANTOM_TEXT: &str = "\u{0}";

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
        let ignores = files
            .iter()
            .filter(|f| f.rsplit('/').next() == Some(".gitignore"))
            .map(|f| {
                let d = dir_of(f);
                (fold(d), texts.get(f).and_then(|t| matcher(d, t)))
            })
            .collect();
        IndexFs {
            files: Arc::new(files),
            dirs: Arc::new(dirs),
            texts: Arc::new(texts),
            folded: Arc::new(folded),
            walk: Arc::new(Walk {
                ignores,
                ..Walk::default()
            }),
            foreign: None,
        }
    }

    /// Marks the paths another partition owns as unknown to this view. Its caller leaves them out of `files`.
    pub fn foreign(mut self, foreign: Foreign) -> IndexFs {
        self.foreign = Some(foreign);
        self
    }

    /// Whether another partition owns the path, or on Windows, whose file systems ignore case, a spelling of it that
    /// differs only in case. Such a path may exist for tsc whether or not the index holds it, so a lookup of it proves
    /// nothing: no answer here depends on which files another language has.
    // shortcut: the spellings tried are the path as written, in lower and upper case and with each name capitalised
    // (`cargo.toml`, `CARGO.TOML`, `Cargo.toml`, `.RS`); a mixed spelling of a foreign name that is none of those
    // reads as absent. Widen it when a partition owns names by a pattern those spellings miss.
    fn is_foreign(&self, path: &str) -> bool {
        let Some(f) = &self.foreign else {
            return false;
        };
        if f(path) {
            return true;
        }
        cfg!(windows) && {
            let capitalised = path
                .split('/')
                .map(|c| {
                    let mut cs = c.chars();
                    cs.next().map_or(String::new(), |h| {
                        h.to_ascii_uppercase().to_string() + &cs.as_str().to_ascii_lowercase()
                    })
                })
                .collect::<Vec<_>>()
                .join("/");
            [
                path.to_ascii_lowercase(),
                path.to_ascii_uppercase(),
                capitalised,
            ]
            .iter()
            .any(|p| f(p))
        }
    }

    /// Adds the walk's own inputs, as the indexer records them in `meta` `walk_inputs`: the skipped paths that
    /// resolution may probe, and `.git/info/exclude`.
    pub fn walked(mut self, inputs: Option<&str>) -> IndexFs {
        let Some(v) = inputs.and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok()) else {
            return self;
        };
        let walk = Arc::make_mut(&mut self.walk);
        walk.skipped = v["skipped"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p.as_str())
            .map(fold)
            .collect();
        walk.exclude = v
            .get("exclude")
            .map(|e| e.as_str().and_then(|text| matcher("", text)));
        walk.packages = v["packages"]
            .as_object()
            .into_iter()
            .flat_map(|p| p.values())
            .map(|names| {
                names
                    .as_array()?
                    .iter()
                    .map(|n| n.as_str().map(String::from))
                    .collect()
            })
            .collect();
        self
    }

    /// Whether an installed package may declare an ambient module of this name: a `node_modules` directory inside the
    /// root holds a script declaration file that declares it, or what one holds is unknown. Every directory counts,
    /// not only those above the importing file: ambient modules are global to a program, whose other files may load
    /// packages from another `node_modules`.
    pub fn package_ambient(&self, spec: &str, allow_js: bool) -> bool {
        let js = format!("{}{spec}", super::packages::JS);
        self.walk.packages.iter().any(|names| {
            names.as_ref().is_none_or(|n| {
                n.contains(spec)
                    || (allow_js && (n.contains(&js) || n.contains(super::packages::JS)))
            })
        })
    }

    /// Whether a path the index does not hold may still exist for tsc: under a built-in ignored name, in a directory
    /// with nothing indexed (absent, ignored, skipped or another repository), skipped by the walk, or ignored as the
    /// walk decides: by the deepest indexed `.gitignore` rule that matches it (one whose text is not held matches
    /// anything), else by `.git/info/exclude` (one not read matches anything), as a file or a directory, or it lies below
    /// a directory those rules ignore.
    pub fn may_exist(&self, path: &str) -> bool {
        if self.is_foreign(path) {
            return true;
        }
        if path.split('/').any(|c| {
            crate::data_name::is_data_component(c)
                || crate::discover::BUILT_IN
                    .iter()
                    .any(|b| b.eq_ignore_ascii_case(c))
        }) {
            return true;
        }
        let dir = dir_of(path);
        if (!dir.is_empty() && self.spelling(dir).is_none())
            || self.walk.skipped.contains(&fold(path))
        {
            return true;
        }
        // a directory the rules ignore is walked only for the files git tracks in it: what else is in it may exist
        let mut above = dir;
        while !above.is_empty() {
            if self.rules_ignore(above, &[true]) {
                return true;
            }
            above = dir_of(above);
        }
        self.rules_ignore(path, &[false, true])
    }

    /// Whether the walk's rules ignore a path, matched as a file (`false`), a directory (`true`) or either: the deepest
    /// `.gitignore` that matches decides, else `.git/info/exclude`; rules not held ignore everything.
    fn rules_ignore(&self, path: &str, as_dir: &[bool]) -> bool {
        let at = abs(path);
        let hit = |g: &Gitignore| {
            let matched = |as_dir: &bool| g.matched(&at, *as_dir);
            if as_dir.iter().map(matched).any(|m| m.is_ignore()) {
                Some(true)
            } else if as_dir.iter().map(matched).any(|m| m.is_whitelist()) {
                Some(false)
            } else {
                None
            }
        };
        let mut d = dir_of(path);
        loop {
            match self.walk.ignores.get(&fold(d)) {
                Some(None) => return true,
                Some(Some(g)) => {
                    if let Some(h) = hit(g) {
                        return h;
                    }
                }
                None => {}
            }
            if d.is_empty() {
                break;
            }
            d = dir_of(d);
        }
        match &self.walk.exclude {
            None => false,
            Some(None) => true,
            Some(Some(g)) => hit(g) == Some(true),
        }
    }

    /// A path the index lacks that tsc may find ([IndexFs::may_exist]): `oxc_resolver` sees it as a file and a
    /// directory, so an answer it leads to, or that it comes before, is not proven. Never one under `node_modules`,
    /// whose files are packages (`external`) either way, nor one with an 8.3 alias form (`~`), which stays refused.
    pub fn phantom(&self, rel: &str) -> bool {
        self.spelling(rel).is_none()
            && !rel
                .split('/')
                .any(|c| c.eq_ignore_ascii_case("node_modules") || c.contains('~'))
            && self.may_exist(rel)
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
    /// components pass the confinement syntax rules (architecture `10).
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
        let rel = IndexFs::rel(path)?;
        match self.spelling(&rel) {
            Some(r) if self.files.contains(&r) => Ok(FileMetadata::new(true, false, false)),
            Some(_) => Ok(FileMetadata::new(false, true, false)),
            None if self.phantom(&rel) => Ok(FileMetadata::new(true, true, false)),
            None => Err(io::Error::new(io::ErrorKind::NotFound, "not indexed")),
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
        let rel = IndexFs::rel(path)?;
        let Some(rel) = self.spelling(&rel) else {
            if self.phantom(&rel) {
                return Ok(PHANTOM_TEXT.to_string());
            }
            return Err(io::Error::new(io::ErrorKind::NotFound, "not indexed"));
        };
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
        // a file of another partition at the exact path may shadow the `.json` fallback: unknown
        if self.is_foreign(&t) {
            return Extended::Unread;
        }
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

/// A bare specifier names a package (or a `paths` entry); relative ones are `.` or `..`, alone or before a slash, as
/// tsc's `PathIsRelative` reads them (`.lib/a` is bare).
pub(super) fn bare(spec: &str) -> bool {
    !(matches!(spec, "." | "..")
        || ["./", ".\\", "../", "..\\"]
            .iter()
            .any(|p| spec.starts_with(p)))
}

/// Whether a path ends with an extension tsc removes (`extensionsToRemove`): a `paths` substitution with one is
/// tried as written first.
fn has_extension(path: &str) -> bool {
    [
        ".d.ts", ".d.mts", ".d.cts", ".mjs", ".mts", ".cjs", ".cts", ".ts", ".js", ".tsx", ".jsx",
        ".json",
    ]
    .iter()
    .any(|e| path.ends_with(e))
}

/// A declaration file with an arbitrary extension (`styles.d.css.ts`), which tsc binds only for a declaration file
/// or under `allowArbitraryExtensions`.
fn arbitrary_declaration(path: &str) -> bool {
    let parts: Vec<&str> = path.rsplit('/').next().unwrap_or(path).split('.').collect();
    let n = parts.len();
    n >= 4 && parts[n - 1].eq_ignore_ascii_case("ts") && parts[n - 3].eq_ignore_ascii_case("d")
}

/// Whether tsc reads a file as a declaration file.
pub(super) fn declaration_file(path: &str) -> bool {
    [".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .any(|e| path.ends_with(e))
        || arbitrary_declaration(path)
}

/// A file at the root, from which a root-relative path is resolved as a relative specifier.
const ROOT_FILE: &str = "_";

/// The longest `extends` chain provemap follows (architecture §10); a longer one is `parse_error`.
pub(crate) const MAX_EXTENDS: usize = 64;
/// The most distinct configs a project-reference closure may hold, the origin included; more is `cfg_unknown`.
pub(crate) const MAX_PROJECT_REFERENCES: usize = 64;

/// `dir` joined with a relative value, or none when it leaves the root.
pub(super) fn join_inside(dir: &str, value: &str) -> Option<String> {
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
    serde_json::from_str(&strip_jsonc(text)).ok()
}

/// The text without its comments, trailing commas and byte order mark.
pub(super) fn strip_jsonc(text: &str) -> String {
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
    cleaned.trim_start_matches('\u{feff}').to_string()
}

/// What a config and the configs it extends say about the files it holds and how it resolves, with tsc's inheritance
/// (a value in a config replaces the ones it extends; a later `extends` entry replaces an earlier one): `files`,
/// `include` and `exclude` entries and `outDir`/`declarationDir` as root-relative paths, `None` for one provemap cannot
/// evaluate, and the `compilerOptions` by name, matched exactly as tsc 7.0.2 does (it ignores `Module`), with the
/// directory of the config that sets each. References are the config's own, as tsc does not inherit them.
#[derive(Debug, Default)]
struct Conf {
    files: Option<Vec<Option<String>>>,
    include: Option<Vec<Option<String>>>,
    exclude: Option<Vec<Option<String>>>,
    out: [Option<Option<String>>; 2],
    references: Vec<Option<String>>,
    opts: HashMap<String, (String, serde_json::Value)>,
}

impl Conf {
    fn opt(&self, key: &str) -> Option<&serde_json::Value> {
        self.opts.get(key).map(|(_, v)| v).filter(|v| !v.is_null())
    }
}

/// How tsc 7.0.2 resolves the specifiers of the files a config governs, as far as provemap models it (checked
/// against its answers and its source): `node16`/`nodenext` resolution (`node`; `node16` also for `node18` and
/// `node20`, which lack `#/` imports), where a file's format comes from its extension or its `package.json` `type`,
/// conditions include `node`, and an ESM import names a file only with its extension; or `bundler` resolution (also
/// what `node`, `node10` and `classic` mean in TypeScript 7), whose declarations import with `require` conditions
/// under `module: commonjs` (`cjs`) and in `.cts` files. `import x = require(…)` always uses `require` conditions.
/// `custom`: `customConditions`; `json`: whether `.json` files resolve (`resolveJsonModule` and its default).
#[derive(Clone, Debug, Default)]
struct Mode {
    node: bool,
    node16: bool,
    cjs: bool,
    custom: Vec<String>,
    json: bool,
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
/// an `exclude` pattern also matches everything below what it matches. ASCII letters are folded on Windows (callers
/// refuse names that are not ASCII, which tsc folds its own way). Time: the product of the pattern's and the path's
/// lengths.
fn glob(pattern: &str, path: &str, include: bool) -> bool {
    let fold = |s: &str| {
        if cfg!(windows) {
            s.to_ascii_lowercase()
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
    // m[i][j]: p[i..] matches s[j..]
    let mut m = vec![vec![false; s.len() + 1]; p.len() + 1];
    for i in (0..=p.len()).rev() {
        for j in (0..=s.len()).rev() {
            m[i][j] = if i == p.len() {
                j == s.len() || !include
            } else if p[i] == "**" {
                m[i + 1][j]
                    || (j < s.len()
                        && (!include
                            || (s.len() - j > 1
                                && !s[j].starts_with('.')
                                && !IMPLICIT_EXCLUDE.contains(&s[j])))
                        && m[i][j + 1])
            } else {
                j < s.len() && m[i + 1][j + 1] && glob_name(p[i], s[j], include)
            };
        }
    }
    m[0][0]
}

const IMPLICIT_EXCLUDE: [&str; 3] = ["node_modules", "bower_components", "jspm_packages"];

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

/// `*` and `?` matching that backtracks only to the last `*` (time: the product of the lengths).
fn wildcard(p: &[char], s: &[char]) -> bool {
    let (mut pi, mut si) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, si));
            pi += 1;
        } else if let Some((sp, ss)) = star {
            pi = sp + 1;
            si = ss + 1;
            star = Some((sp, ss + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// The paths tsc tries, in order, for a path written with its extension, as an ESM import under `node16`/`nodenext`
/// asks: the extension is replaced (`./a.js` names `a.ts`, `a.tsx`, `a.d.ts`, `a.js` or `a.jsx`), never added.
fn esm_candidates(path: &str) -> Vec<String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let Some(dot) = name.rfind('.') else {
        return vec![];
    };
    let ext = [".d.ts", ".d.mts", ".d.cts"]
        .into_iter()
        .find(|e| path.ends_with(e))
        .unwrap_or(&name[dot..]);
    let base = &path[..path.len() - ext.len()];
    let tries: Vec<String> = match ext {
        ".mjs" | ".mts" | ".d.mts" => [".mts", ".d.mts", ".mjs"].map(String::from).to_vec(),
        ".cjs" | ".cts" | ".d.cts" => [".cts", ".d.cts", ".cjs"].map(String::from).to_vec(),
        ".json" => [".d.json.ts", ".json"].map(String::from).to_vec(),
        ".tsx" | ".jsx" => [".tsx", ".ts", ".d.ts", ".jsx", ".js"]
            .map(String::from)
            .to_vec(),
        ".ts" | ".d.ts" | ".js" => [".ts", ".tsx", ".d.ts", ".js", ".jsx"]
            .map(String::from)
            .to_vec(),
        e => vec![format!(".d{e}.ts")],
    };
    tries.into_iter().map(|t| format!("{base}{t}")).collect()
}

/// The substitutions of tsc's `paths` entry for a specifier: the key equal to it, else the pattern with one `*`
/// whose prefix is longest (the first of those in source order, as `findBestPatternMatch`), with `*` replaced by what
/// it matched.
fn paths_for(
    paths: &serde_json::Map<String, serde_json::Value>,
    spec: &str,
) -> Option<Vec<String>> {
    let subs = |v: &serde_json::Value, star: &str| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t.as_str())
            .map(|t| t.replacen('*', star, 1))
            .collect()
    };
    if let Some(v) = paths.get(spec).filter(|_| !spec.contains('*')) {
        return Some(subs(v, ""));
    }
    paths
        .iter()
        .filter(|(k, _)| k.matches('*').count() == 1)
        .filter_map(|(k, v)| {
            let (pre, suf) = k.split_once('*')?;
            (spec.len() >= pre.len() + suf.len() && spec.starts_with(pre) && spec.ends_with(suf))
                .then(|| (pre.len(), subs(v, &spec[pre.len()..spec.len() - suf.len()])))
        })
        .fold(
            None,
            |best: Option<(usize, Vec<String>)>, (n, s)| match best {
                Some((m, _)) if m >= n => best,
                _ => Some((n, s)),
            },
        )
        .map(|(_, s)| s)
}

/// Module resolution for one graph state: a resolver per governing config and condition set, and every answer kept.
pub(super) struct Modules {
    fs: IndexFs,
    resolvers: HashMap<(Option<String>, bool), ResolverGeneric<IndexFs>>,
    answers: HashMap<(String, String, bool), Result<String, Reason>>,
    confs: HashMap<String, Result<Arc<Conf>, Reason>>,
    governs: HashMap<String, Result<Option<String>, Reason>>,
    any_config: Option<bool>,
    relative_modes: Option<Option<bool>>,
    /// The configs [Modules::load] is reading, and whether one of them reached [MAX_EXTENDS] (no answer on that path
    /// is kept, so each config's answer does not depend on the chain it was first read through).
    loading: usize,
    cut: bool,
}

impl Modules {
    pub fn new(fs: IndexFs) -> Modules {
        Modules {
            fs,
            resolvers: HashMap::new(),
            answers: HashMap::new(),
            confs: HashMap::new(),
            governs: HashMap::new(),
            any_config: None,
            relative_modes: None,
            loading: 0,
            cut: false,
        }
    }

    /// The indexed spelling of a file's path.
    fn indexed(&self, path: &str) -> Option<String> {
        self.fs.spelling(path).filter(|p| self.fs.files.contains(p))
    }

    /// [IndexFs::package_ambient].
    pub fn package_ambient(&self, spec: &str, allow_js: bool) -> bool {
        self.fs.package_ambient(spec, allow_js)
    }

    /// Adds the walk's own inputs ([IndexFs::walked]).
    pub fn walked(mut self, inputs: Option<&str>) -> Modules {
        self.fs = self.fs.walked(inputs);
        self
    }

    /// The nearest config above a file: `tsconfig.json`, else `jsconfig.json`, in each directory up to the root;
    /// `cfg_unknown` when one tsc would read first may exist unindexed ([Modules::may_exist]).
    fn nearest(&mut self, file: &str) -> Result<Option<String>, Reason> {
        let mut d = dir_of(file);
        loop {
            for n in ["tsconfig.json", "jsconfig.json"] {
                let c = if d.is_empty() {
                    n.to_string()
                } else {
                    format!("{d}/{n}")
                };
                if let Some(c) = self.indexed(&c) {
                    return Ok(Some(c));
                }
                if self.fs.may_exist(&c) {
                    return Err(Reason::CfgUnknown);
                }
            }
            if d.is_empty() {
                return Ok(None);
            }
            d = dir_of(d);
        }
    }

    /// The config whose options govern a file's specifiers, as tsc's language service (7.0.2) picks it: the one
    /// config that the nearest config's project references reach, directly or not, and that includes the file (it
    /// holds the file even when the nearest includes it too), else the nearest when it includes the file; none when
    /// no config is above the file and the index holds no `tsconfig.json` or `jsconfig.json` (tsc's inferred
    /// project). `cfg_unknown` otherwise: the nearest may still hold the file through an import, tsc may look further
    /// up, and a project that a file opened earlier loaded may hold a file no config is above.
    // shortcut: a file no config above it includes is not proven, though tsc may find it in the nearest project's
    // imports or an ancestor config; follow imports when a corpus shows such files matter.
    fn governing(&mut self, file: &str) -> Result<Option<String>, Reason> {
        if let Some(g) = self.governs.get(file) {
            return g.clone();
        }
        let g = match self.nearest(file) {
            Err(why) => Err(why),
            Ok(None) if self.has_config() => Err(Reason::CfgUnknown),
            Ok(None) => Ok(None),
            Ok(Some(near)) => self.load(&near).and_then(|conf| {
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

    /// Whether the index holds a `tsconfig.json` or `jsconfig.json` anywhere.
    fn has_config(&mut self) -> bool {
        let files = &self.fs.files;
        *self.any_config.get_or_insert_with(|| {
            files.iter().any(|f| {
                let n = f.rsplit('/').next().unwrap_or(f);
                n.eq_ignore_ascii_case("tsconfig.json") || n.eq_ignore_ascii_case("jsconfig.json")
            })
        })
    }

    /// The configs a config's project references reach, directly or not, that include a file (a reference to a
    /// directory names its `tsconfig.json`; one no file has is skipped, as tsc does); `cfg_unknown` when one cannot
    /// be read or evaluated, or may exist unindexed.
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
                let Some(r) = self.indexed(&r) else {
                    if self.fs.may_exist(&r) {
                        return Err(Reason::CfgUnknown);
                    }
                    continue;
                };
                if !seen.insert(r.clone()) {
                    continue;
                }
                if seen.len()
                    > crate::settings::get()
                        .graph
                        .typescript
                        .project_reference_max_configs
                {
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
    /// and defaults to `outDir` and `declarationDir`); `None` when provemap cannot tell, as for a name or pattern
    /// that is not ASCII, which tsc compares with its own case folding.
    fn includes(&self, conf: &Conf, config: &str, file: &str) -> Option<bool> {
        let ascii = |p: &str| p.is_ascii().then_some(());
        ascii(file)?;
        let same = |p: &str| {
            if cfg!(windows) {
                p.eq_ignore_ascii_case(file)
            } else {
                p == file
            }
        };
        for p in conf.files.iter().flatten() {
            let p = p.as_ref()?;
            ascii(p)?;
            if same(p) {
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
            ascii(p)?;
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
            let p = p?;
            ascii(&p)?;
            if glob(&p, file, false) {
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
        if self.loading >= crate::settings::get().graph.typescript.extends_max_depth {
            self.cut = true;
            return Err(Reason::ParseError);
        }
        // a cycle finds this while the config is read
        self.confs
            .insert(config.to_string(), Err(Reason::ParseError));
        let outer = std::mem::take(&mut self.cut);
        self.loading += 1;
        let c = self.read_conf(config).map(Arc::new);
        self.loading -= 1;
        if self.cut {
            self.confs.remove(config);
        } else {
            self.confs.insert(config.to_string(), c.clone());
        }
        self.cut |= outer;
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
                    conf.opts
                        .extend(b.opts.iter().map(|(k, v)| (k.clone(), v.clone())));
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
        for (k, v) in opts.and_then(|o| o.as_object()).into_iter().flatten() {
            conf.opts.insert(k.clone(), (dir.clone(), v.clone()));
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

    /// How a config's files resolve ([Mode]). Of the options tsc 7.0.2 reads to resolve a module (those its option
    /// declarations mark `AffectsModuleResolution` and those its resolver reads), provemap models `module`,
    /// `moduleResolution`, `target` (only as `module`'s default), `paths`, `baseUrl` (not read by tsc 7),
    /// `customConditions`, `resolveJsonModule`, `moduleSuffixes` `[""]`, `resolvePackageJsonExports` and
    /// `resolvePackageJsonImports` true, and `noResolve` false; `allowJs`/`checkJs`, `outDir`, `declarationDir`,
    /// `rootDir` and `jsx` change only answers in a package's `exports`/`imports`, which [Modules::checked] leaves
    /// not proven where they could; `typeRoots`, `types`, `jsxImportSource`, `preserveSymlinks` (links are never
    /// indexed), `maxNodeModuleJsDepth`, `moduleDetection`, `forceConsistentCasingInFileNames`,
    /// `allowArbitraryExtensions` and `traceResolution` change no answer to an import provemap resolves. Any other value
    /// of a modelled option, a pair tsc rejects, or no `module` beside a `target` other than ES2015 or later, is
    /// `cfg_unknown`.
    fn mode(&mut self, config: Option<&str>) -> Result<Mode, Reason> {
        let Some(config) = config else {
            return Ok(Mode {
                json: true,
                ..Mode::default()
            });
        };
        let conf = self.load(config)?;
        let unknown = Err(Reason::CfgUnknown);
        let lower = |key: &str| -> Result<Option<String>, Reason> {
            match conf.opt(key) {
                None => Ok(None),
                Some(v) => v
                    .as_str()
                    .map(|s| Some(s.to_ascii_lowercase()))
                    .ok_or(Reason::CfgUnknown),
            }
        };
        let module = lower("module")?;
        let node_module = matches!(
            module.as_deref(),
            Some("node16" | "node18" | "node20" | "nodenext")
        );
        let cjs = match module.as_deref() {
            None => match lower("target")?.as_deref() {
                None | Some("es6" | "esnext") => false,
                Some(t) if t.len() == 6 && t.starts_with("es20") => false,
                // ES3/ES5 imply CommonJS; other values are not checked
                Some(_) => return unknown,
            },
            Some("commonjs") => true,
            Some("es2015" | "es6" | "es2020" | "es2022" | "esnext" | "preserve" | "umd") => false,
            Some(_) if node_module => false,
            Some(_) => return unknown,
        };
        let (node, node16) = match lower("moduleResolution")?.as_deref() {
            None => (
                node_module,
                node_module && module.as_deref() != Some("nodenext"),
            ),
            Some("node16") if node_module => (true, true),
            Some("nodenext") if node_module => (true, false),
            Some("bundler" | "node" | "node10" | "classic") if !node_module => (false, false),
            Some(_) => return unknown,
        };
        let custom = match conf.opt("customConditions") {
            None => vec![],
            Some(v) => v
                .as_array()
                .and_then(|a| a.iter().map(|c| c.as_str().map(String::from)).collect())
                .ok_or(Reason::CfgUnknown)?,
        };
        let json = match conf.opt("resolveJsonModule") {
            None => matches!(module.as_deref(), Some("node20" | "nodenext")) || !node,
            Some(v) => v.as_bool().ok_or(Reason::CfgUnknown)?,
        };
        let is =
            |key: &str, default: serde_json::Value| conf.opt(key).is_none_or(|v| *v == default);
        if !is("moduleSuffixes", serde_json::json!([""]))
            || !is("rootDirs", serde_json::json!([]))
            || !is("resolvePackageJsonExports", serde_json::json!(true))
            || !is("resolvePackageJsonImports", serde_json::json!(true))
            || !is("noResolve", serde_json::json!(false))
        {
            return unknown;
        }
        Ok(Mode {
            node,
            node16,
            cjs,
            custom,
            json,
        })
    }

    /// Whether a file is CommonJS under `node16`/`nodenext`: `.cts`, or not `.mts` and its package scope has no
    /// `"type": "module"`.
    fn node_cjs(&mut self, file: &str) -> Result<bool, Reason> {
        if file.ends_with(".cts") {
            return Ok(true);
        }
        if file.ends_with(".mts") {
            return Ok(false);
        }
        Ok(self
            .scope(file)?
            .is_none_or(|j| j.get("type").and_then(|t| t.as_str()) != Some("module")))
    }

    /// A file's package scope as tsc finds it: the nearest `package.json` above it, `None` when there is none;
    /// `cfg_unknown` when that `package.json` cannot be read or may exist unindexed.
    fn scope(&self, file: &str) -> Result<Option<serde_json::Value>, Reason> {
        let mut d = dir_of(file);
        loop {
            let p = if d.is_empty() {
                "package.json".to_string()
            } else {
                format!("{d}/package.json")
            };
            if let Some(p) = self.indexed(&p) {
                return self
                    .fs
                    .texts
                    .get(&p)
                    .and_then(|t| parse_jsonc(t))
                    .filter(|j| j.is_object())
                    .map(Some)
                    .ok_or(Reason::CfgUnknown);
            }
            if self.fs.may_exist(&p) {
                return Err(Reason::CfgUnknown);
            }
            if d.is_empty() {
                return Ok(None);
            }
            d = dir_of(d);
        }
    }

    /// An ESM import's answer under `node16`/`nodenext` where provemap decides it itself: a relative specifier, and
    /// a bare one a `paths` entry maps (tsc tries a substitution with an extension as written first); `None` for a
    /// bare specifier no `paths` entry maps. A mapped one whose substitutions name nothing is `cfg_unknown`: tsc goes
    /// on to packages, which `oxc_resolver` would not separate from the substitutions it extends. A candidate tsc may
    /// find although the index lacks it ([IndexFs::phantom]) before the first indexed one is `cfg_unknown`; `.json`
    /// files are candidates only when [Mode::json].
    fn esm(
        &mut self,
        config: Option<&str>,
        mode: &Mode,
        from: &str,
        spec: &str,
    ) -> Option<Result<String, Reason>> {
        let first = |m: &Modules, cands: &[String]| {
            cands
                .iter()
                .filter(|c| mode.json || !c.ends_with(".json"))
                .find_map(|c| match m.indexed(c) {
                    Some(f) => Some(Ok(f)),
                    None => m.fs.phantom(c).then_some(Err(Reason::CfgUnknown)),
                })
        };
        if !bare(spec) {
            return Some(match join_inside(dir_of(from), spec) {
                None => Err(Reason::OutsideRoot),
                Some(c) => first(self, &esm_candidates(&c)).unwrap_or(Err(Reason::MissingFile)),
            });
        }
        let conf = self.load(config?).ok()?;
        let (dir, paths) = conf.opts.get("paths")?;
        let subs = paths_for(paths.as_object()?, spec)?;
        for s in subs {
            let Some(c) = join_inside(dir, &s) else {
                return Some(Err(Reason::OutsideRoot));
            };
            if has_extension(&s)
                && let Some(a) = first(self, std::slice::from_ref(&c))
            {
                return Some(a);
            }
            if let Some(a) = first(self, &esm_candidates(&c)) {
                return Some(a);
            }
        }
        Some(Err(Reason::CfgUnknown))
    }

    /// The root-relative path of the file a specifier written in `from` names, or why there is none. `require`: the
    /// specifier of `import x = require(…)`.
    pub fn resolve(&mut self, from: &str, spec: &str, require: bool) -> Result<String, Reason> {
        let key = (from.to_string(), spec.to_string(), require);
        if let Some(a) = self.answers.get(&key) {
            return a.clone();
        }
        let a = self
            .answer(from, spec, require)
            .and_then(|p| self.arbitrary(from, p));
        self.answers.insert(key, a.clone());
        a
    }

    fn answer(&mut self, from: &str, spec: &str, require: bool) -> Result<String, Reason> {
        if spec.is_empty() {
            return Err(Reason::NoSuchTarget);
        }
        if spec.contains('\t') {
            // import attributes follow the specifier: a `resolution-mode` attribute changes the conditions
            return Err(Reason::CfgUnknown);
        }
        if outside_root_specifier(spec) {
            return Err(Reason::OutsideRoot);
        }
        // what the governing config says may change what any specifier names
        let config = match self.governing(from) {
            Ok(c) => c,
            Err(Reason::CfgUnknown) if !bare(spec) => return self.relative_anywhere(from, spec),
            Err(why) => return Err(why),
        };
        let mode = self.mode(config.as_deref())?;
        let cjs = require
            || if mode.node {
                self.node_cjs(from)?
            } else {
                from.ends_with(".cts") || (!from.ends_with(".mts") && mode.cjs)
            };
        if mode.node16 && spec.starts_with("#/") {
            // `node16` resolution lacks the `#/` imports `oxc_resolver` supports
            return Err(Reason::CfgUnknown);
        }
        if mode.node && !cjs {
            if let Some(a) = self.esm(config.as_deref(), &mode, from, spec) {
                return a;
            }
        } else if bare(spec)
            && let Some(a) = self.mapped(config.as_deref(), &mode, cjs, spec)
        {
            return a;
        }
        if bare(spec) && spec.starts_with('.') {
            // a bare name `oxc_resolver` would read as relative (`.lib/a`): tsc looks for it in packages
            return Err(Reason::External);
        }
        self.answer_with(config, &mode, cjs, from, spec)
    }

    /// tsc's `paths` lookup for a bare specifier outside the ESM scan: each substitution in order, as written first
    /// when it has an extension (`oxc_resolver` replaces it), then as `oxc_resolver` resolves it as a relative path;
    /// `None` when no entry maps the specifier or no substitution names a file (tsc goes on to packages).
    fn mapped(
        &mut self,
        config: Option<&str>,
        mode: &Mode,
        cjs: bool,
        spec: &str,
    ) -> Option<Result<String, Reason>> {
        let conf = self.load(config?).ok()?;
        let (dir, paths) = conf.opts.get("paths")?;
        for s in paths_for(paths.as_object()?, spec)? {
            let Some(c) = join_inside(dir, &s) else {
                return Some(Err(Reason::OutsideRoot));
            };
            let relative = format!("./{c}");
            if has_extension(&s) {
                if let Some(f) = self.indexed(&c) {
                    return Some(self.checked(config, mode, ROOT_FILE, &relative, f));
                }
                if self.fs.phantom(&c) {
                    return Some(Err(Reason::CfgUnknown));
                }
            }
            match self.answer_with(config.map(String::from), mode, cjs, ROOT_FILE, &relative) {
                Err(Reason::MissingFile) => {}
                a => return Some(a),
            }
        }
        None
    }

    /// An answer tsc binds nothing to unless the governing config sets `allowArbitraryExtensions`: a declaration
    /// file with an arbitrary extension, imported from a file that is not a declaration file (`GetResolutionDiagnostic`).
    fn arbitrary(&mut self, from: &str, path: String) -> Result<String, Reason> {
        if !arbitrary_declaration(&path) || declaration_file(from) {
            return Ok(path);
        }
        let allowed = match self.governing(from) {
            Ok(Some(c)) => self.load(&c).is_ok_and(|c| {
                c.opt("allowArbitraryExtensions") == Some(&serde_json::Value::Bool(true))
            }),
            _ => false,
        };
        if allowed {
            Ok(path)
        } else {
            Err(Reason::CfgUnknown)
        }
    }

    /// What `oxc_resolver` answers under a config and condition set.
    fn answer_with(
        &mut self,
        config: Option<String>,
        mode: &Mode,
        cjs: bool,
        from: &str,
        spec: &str,
    ) -> Result<String, Reason> {
        let result = match self.run(config.clone(), mode, cjs, from, spec) {
            // a `package.json` tsc may read although the index lacks it
            Err(ResolveError::Json(e))
                if IndexFs::rel(&e.path).is_ok_and(|r| self.fs.phantom(&r)) =>
            {
                return Err(Reason::CfgUnknown);
            }
            Err(e) if config.is_some() && is_config_error(&e) => return Err(Reason::ParseError),
            r => r,
        };
        match result {
            // the path as the specifier spells it: the indexed spelling names the file
            Ok(path) => match IndexFs::rel(&path) {
                Ok(rel) if self.fs.phantom(&rel) => Err(Reason::CfgUnknown),
                Ok(rel) => match self.fs.spelling(&rel) {
                    Some(rel)
                        if rel
                            .split('/')
                            .any(|s| s.eq_ignore_ascii_case("node_modules")) =>
                    {
                        Err(Reason::External)
                    }
                    Some(rel) => self.checked(config.as_deref(), mode, from, spec, rel),
                    None => Err(Reason::CaseMismatch),
                },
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

    /// A relative specifier in a file whose governing config is one of several indexed configs: its answer when every
    /// config tsc may pick resolves it alike. None may exist unindexed above the file or among the references, and of
    /// the options provemap models only an ESM import under `node16`/`nodenext` changes what a relative specifier
    /// names (the extension is not added), so the answer holds when every indexed config reads and has a modeled
    /// [Mode], and either none uses `node16`/`nodenext` or the ESM answer is the same.
    fn relative_anywhere(&mut self, from: &str, spec: &str) -> Result<String, Reason> {
        match self.nearest(from) {
            Err(_) => return Err(Reason::CfgUnknown),
            Ok(Some(near)) if self.referenced(&near, from).is_err() => {
                return Err(Reason::CfgUnknown);
            }
            Ok(_) => {}
        }
        let node_any = self.relative_modes().ok_or(Reason::CfgUnknown)?;
        let bundler = self.answer_with(None, &Mode::default(), false, from, spec);
        if node_any && self.esm(None, &Mode::default(), from, spec) != Some(bundler.clone()) {
            return Err(Reason::CfgUnknown);
        }
        if bundler.as_ref().is_ok_and(|a| a.ends_with(".json")) {
            // a config tsc may pick may not resolve `.json` files
            return Err(Reason::CfgUnknown);
        }
        bundler
    }

    /// Whether any indexed config uses `node16`/`nodenext`; `None` when one does not read or its [Mode] is not
    /// modeled.
    fn relative_modes(&mut self) -> Option<bool> {
        if let Some(r) = self.relative_modes {
            return r;
        }
        let mut configs: Vec<String> = self
            .fs
            .files
            .iter()
            .filter(|f| {
                let n = f.rsplit('/').next().unwrap_or(f);
                n != "package.json" && super::is_config(n)
            })
            .cloned()
            .collect();
        configs.sort();
        let mut r = Some(false);
        for c in configs {
            match self.mode(Some(&c)) {
                Ok(mode) => r = r.map(|n| n || mode.node),
                Err(_) => {
                    r = None;
                    break;
                }
            }
        }
        self.relative_modes = Some(r);
        r
    }

    /// An in-root answer `oxc_resolver` gave, unless it goes through what provemap does not model (`cfg_unknown`):
    /// a `.json` file where [Mode::json] is false; for a bare specifier no `paths` substitution gives, a package's
    /// `exports`/`imports` holding a versioned `types@…` condition (tsc matches its range against its version), a
    /// JavaScript file (unless `allowJs`, tsc looks for TypeScript files under every condition first), or a file
    /// under the governing config's `outDir` or `declarationDir` (tsc maps such a target back to its source under
    /// `rootDir`); and a directory whose `package.json` sets `typings`, `types`, `main` or `typesVersions`
    /// (or may exist unindexed), which tsc reads in its own way.
    fn checked(
        &mut self,
        config: Option<&str>,
        mode: &Mode,
        from: &str,
        spec: &str,
        rel: String,
    ) -> Result<String, Reason> {
        let unknown = Err(Reason::CfgUnknown);
        if rel.ends_with(".json") && !mode.json {
            return unknown;
        }
        let conf = config.map(|c| self.load(c)).transpose()?;
        // where tsc looks for the target: the specifier joined to the file's directory, or each `paths` substitution
        let bases: Vec<String> = if bare(spec) {
            conf.as_ref()
                .and_then(|c| {
                    let (dir, paths) = c.opts.get("paths")?;
                    let subs = paths_for(paths.as_object()?, spec)?;
                    Some(subs.iter().filter_map(|s| join_inside(dir, s)).collect())
                })
                .unwrap_or_default()
        } else {
            join_inside(dir_of(from), spec).into_iter().collect()
        };
        let stem = |p: &str| {
            let name = p.rsplit('/').next().unwrap_or(p);
            match name.find('.') {
                Some(i) if i > 0 => p[..p.len() - name.len() + i].to_string(),
                _ => p.to_string(),
            }
        };
        for b in &bases {
            let b = b.trim_end_matches('/');
            if rel.starts_with(&format!("{b}/")) {
                let p = format!("{b}/package.json");
                let read = match self.indexed(&p) {
                    Some(p) => self.fs.texts.get(&p).and_then(|t| parse_jsonc(t)),
                    None if self.fs.may_exist(&p) => None,
                    None => continue,
                };
                let Some(j) = read.filter(|j| j.get("typesVersions").is_none()) else {
                    return unknown;
                };
                // tsc's entry: the first non-empty string of `typings`, `types` and `main`; one naming a TypeScript
                // file that is the answer resolves alike, and without one both look for `index`
                let entry = ["typings", "types", "main"]
                    .iter()
                    .find_map(|k| j.get(k).and_then(|v| v.as_str()).filter(|v| !v.is_empty()));
                if let Some(e) = entry {
                    let named = join_inside(b, e).and_then(|t| self.indexed(&t));
                    let ts = [".ts", ".tsx", ".mts", ".cts"]
                        .iter()
                        .any(|x| rel.ends_with(x));
                    if named.as_deref() != Some(rel.as_str()) || !ts {
                        return unknown;
                    }
                }
            }
        }
        if bare(spec) && !bases.iter().any(|b| rel.starts_with(&stem(b))) {
            // the package scope's `exports` (a self-reference) or `imports`
            if let Some(pkg) = self.scope(from)? {
                fn versioned(v: &serde_json::Value) -> bool {
                    match v {
                        serde_json::Value::Object(o) => o
                            .iter()
                            .any(|(k, v)| k.starts_with("types@") || versioned(v)),
                        serde_json::Value::Array(a) => a.iter().any(versioned),
                        _ => false,
                    }
                }
                if ["exports", "imports"]
                    .iter()
                    .any(|k| pkg.get(k).is_some_and(versioned))
                {
                    return unknown;
                }
            }
            if [".js", ".jsx", ".mjs", ".cjs"]
                .iter()
                .any(|e| rel.ends_with(e))
            {
                return unknown;
            }
            for out in conf.iter().flat_map(|c| c.out.iter().flatten()) {
                match out {
                    None => return unknown,
                    Some(o) if o.is_empty() || rel.starts_with(&format!("{o}/")) => return unknown,
                    Some(_) => {}
                }
            }
        }
        Ok(rel)
    }

    fn run(
        &mut self,
        config: Option<String>,
        mode: &Mode,
        cjs: bool,
        from: &str,
        spec: &str,
    ) -> Result<PathBuf, ResolveError> {
        let fs = self.fs.clone();
        let resolver = self
            .resolvers
            .entry((config.clone(), cjs))
            .or_insert_with(|| {
                let mut conditions = vec!["types".to_string()];
                conditions.push(if cjs { "require" } else { "import" }.into());
                if mode.node {
                    conditions.push("node".into());
                }
                conditions.push("default".into());
                conditions.extend(mode.custom.iter().cloned());
                let options = ResolveOptions {
                    tsconfig: config.map(|c| {
                        TsconfigDiscovery::Manual(TsconfigOptions {
                            config_file: abs(&c),
                            references: TsconfigReferences::Disabled,
                        })
                    }),
                    node_path: false,
                    symlinks: false,
                    condition_names: conditions,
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
        // another case names the indexed file where file systems ignore case; elsewhere it is another path, under a
        // directory the index lacks, which may exist unindexed
        let other = format!("{root}{sep}SRC{sep}A.TS");
        assert!(fs.metadata(Path::new(&other)).is_ok());
        assert_eq!(fs.spelling("SRC/A.TS").is_some(), cfg!(windows));
        assert_eq!(fs.phantom("SRC/A.TS"), !cfg!(windows));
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
                m.resolve("src/b/index.ts", s, false),
                Err(Reason::OutsideRoot),
                "{s}"
            );
        }
        assert_eq!(
            m.resolve("src/b/index.ts", "../a", false),
            Ok("src/a.ts".into())
        );
        assert_eq!(
            m.resolve("src/a.ts", "./b", false),
            Ok("src/b/index.ts".into())
        );
        assert_eq!(
            m.resolve("src/a.ts", "./missing", false),
            Err(Reason::MissingFile)
        );
        assert_eq!(m.resolve("src/a.ts", "react", false), Err(Reason::External));
    }

    /// On Windows a specifier names the one indexed path its spelling matches whatever the case; one that matches
    /// several only so, or (elsewhere) any only so in an indexed directory, is `case_mismatch`. Elsewhere a directory
    /// spelled in another case is another directory, which may exist unindexed, so nothing is proven.
    #[test]
    fn specifiers_spelled_in_another_case() {
        let files = ["lib/Util.ts", "src/Ab.ts", "src/aB.ts", "src/main.ts"].map(String::from);
        let mut m = Modules::new(IndexFs::new(files, HashMap::new()));
        let one = m.resolve("src/main.ts", "../LIB/util", false);
        if cfg!(windows) {
            assert_eq!(one, Ok("lib/Util.ts".into()));
        } else {
            assert_eq!(one, Err(Reason::CfgUnknown));
        }
        assert_eq!(
            m.resolve("src/main.ts", "./ab", false),
            Err(Reason::CaseMismatch)
        );
        assert_eq!(
            m.resolve("src/main.ts", "./Ab", false),
            Ok("src/Ab.ts".into())
        );
        assert_eq!(
            m.resolve("src/main.ts", "./missing", false),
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
        assert_eq!(m.resolve("app/a.ts", "lib/x", false), Err(Reason::External));
        assert_eq!(
            m.resolve("app/a.ts", "~/lib/x", false),
            Ok("app/lib/x.ts".into())
        );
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
            let got = m.resolve("src/a.ts", "x", false);
            if outside {
                assert_eq!(got, Err(Reason::OutsideRoot), "{text}");
            } else {
                assert_eq!(got, Ok("lib/x.ts".into()), "{text}");
            }
            // a config provemap cannot read leaves relative specifiers not proven too (`rootDirs` and the module
            // options may change what they name)
            let want = if outside {
                Err(Reason::OutsideRoot)
            } else {
                Ok("lib/x.ts".into())
            };
            assert_eq!(m.resolve("src/a.ts", "../lib/x", false), want, "{text}");
        }
    }
    /// An `extends` entry provemap cannot read (not indexed, which may be ignored rather than missing, or not a JSON
    /// object), of another type, or in a cycle leaves every specifier not proven; an indexed one is followed.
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
            assert_eq!(m.resolve("src/a.ts", "x", false), want, "{text}");
            assert_eq!(m.resolve("src/a.ts", "../lib/x", false), want, "{text}");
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

    /// Finding 34: matching takes time polynomial in the pattern's and the path's lengths, however many `*` and
    /// `**` the pattern holds (backtracking took about 2.7 times longer per `*`).
    #[test]
    fn wildcard_matching_is_not_exponential() {
        let started = std::time::Instant::now();
        let stars = format!("{}*b.ts", "*a".repeat(30));
        let name = format!("{}.ts", "a".repeat(40));
        assert!(!glob(&stars, &name, true));
        assert!(!glob(&stars, &name, false));
        let deep = format!("{}x.ts", "**/".repeat(30));
        let path = format!("{}y.ts", "d/".repeat(30));
        assert!(!glob(&deep, &path, true));
        assert!(!glob(&deep, &path, false));
        assert!(glob(&format!("{}*a.ts", "*a".repeat(30)), &name, true));
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }
}
