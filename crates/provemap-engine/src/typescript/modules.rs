//! TypeScript module resolution over the index (docs/architecture.md §3, "Confined filesystem access"): `oxc_resolver`
//! runs its TypeScript (`moduleResolution: bundler`) algorithm over [IndexFs], a file system that answers from the
//! indexed paths and the stored text of `package.json` and `tsconfig` files, under a virtual root. Nothing reads the
//! disk. Absolute, UNC and device specifiers, and `tsconfig` `extends`, `baseUrl` and `paths` values that are
//! absolute or leave the root, are `outside_root`; a module found under `node_modules` is `external`.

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
        Ok(without_base_url(text).unwrap_or_else(|| text.clone()))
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

/// A `tsconfig` without its `compilerOptions.baseUrl`, which TypeScript 7 (the oracle's version) no longer reads;
/// `None` when the text has none.
fn without_base_url(text: &str) -> Option<String> {
    let mut json = parse_jsonc(text)?;
    json.get_mut("compilerOptions")?
        .as_object_mut()?
        .remove("baseUrl")?;
    Some(json.to_string())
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

/// Module resolution for one graph state: a resolver per governing `tsconfig.json`, and every answer kept.
pub(super) struct Modules {
    fs: IndexFs,
    resolvers: HashMap<Option<String>, ResolverGeneric<IndexFs>>,
    answers: HashMap<(String, String), Result<String, Reason>>,
    outside: HashMap<String, bool>,
}

impl Modules {
    pub fn new(fs: IndexFs) -> Modules {
        Modules {
            fs,
            resolvers: HashMap::new(),
            answers: HashMap::new(),
            outside: HashMap::new(),
        }
    }

    /// The nearest `tsconfig.json` in the directories above a file, inside the root.
    // shortcut: the nearest tsconfig.json governs a file, whatever its `include`, `files` and project references
    // say; read them when a corpus shows a file governed by another config.
    fn config_of(&self, file: &str) -> Option<String> {
        let mut d = dir_of(file);
        loop {
            let c = if d.is_empty() {
                "tsconfig.json".to_string()
            } else {
                format!("{d}/tsconfig.json")
            };
            if self.fs.files.contains(&c) && self.fs.texts.contains_key(&c) {
                return Some(c);
            }
            if d.is_empty() {
                return None;
            }
            d = dir_of(d);
        }
    }

    /// Whether a `tsconfig` (or one it extends inside the root) has an `extends`, `baseUrl` or `paths` value that is
    /// absolute or leaves the root, or extends a file inside the root whose text is not held.
    fn config_outside(&mut self, config: &str, depth: u32) -> bool {
        if let Some(&o) = self.outside.get(config) {
            return o;
        }
        let o = depth > 8 || self.check_config(config, depth);
        self.outside.insert(config.to_string(), o);
        o
    }

    fn check_config(&mut self, config: &str, depth: u32) -> bool {
        let Some(json) = self.fs.texts.get(config).and_then(|t| parse_jsonc(t)) else {
            return false;
        };
        let dir = dir_of(config).to_string();
        let leaves = |v: &str, base: &str| {
            outside_root_specifier(v) || (v.starts_with('.') && join_inside(base, v).is_none())
        };
        let mut extends = vec![];
        match json.get("extends") {
            Some(serde_json::Value::String(s)) => extends.push(s.clone()),
            Some(serde_json::Value::Array(a)) => {
                extends.extend(a.iter().filter_map(|v| v.as_str().map(str::to_string)))
            }
            _ => {}
        }
        let opts = json.get("compilerOptions");
        let base = opts.and_then(|o| o.get("baseUrl")).and_then(|v| v.as_str());
        if let Some(b) = base
            && (outside_root_specifier(b) || join_inside(&dir, b).is_none())
        {
            return true;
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
                        return true;
                    }
                }
            }
        }
        for e in extends {
            if leaves(&e, &dir) {
                return true;
            }
            if e.starts_with('.')
                && let Some(target) = join_inside(&dir, &e)
            {
                let target = if self.fs.texts.contains_key(&target) {
                    target
                } else {
                    format!("{target}.json")
                };
                // one that cannot be read may set anything
                if !self.fs.texts.contains_key(&target) || self.config_outside(&target, depth + 1) {
                    return true;
                }
            }
        }
        false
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
        let config = self.config_of(from);
        if bare(spec) && config.as_deref().is_some_and(|c| self.config_outside(c, 0)) {
            // a `paths` or `baseUrl` value outside the root may be what this specifier names
            return Err(Reason::OutsideRoot);
        }
        let first = self.run(config.clone(), from, spec);
        let result = match first {
            Err(e) if config.is_some() && is_config_error(&e) => self.run(None, from, spec),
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
            (r#"{"extends": "./missing.json"}"#, true),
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
}
