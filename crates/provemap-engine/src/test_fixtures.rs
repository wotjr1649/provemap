//! Revision-15 fixture support for crate-private tests (the counterpart of tests/common for integration tests).

use std::path::{Path, PathBuf};

/// A new fixture directory under %TEMP%, whose volume must keep 8.3 short names. Its name is unique to this run and an
/// existing directory is never reused or removed; a test removes its fixture only after all its assertions passed.
pub(crate) fn temp_fixture(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let d = std::env::temp_dir().join(format!(
        "provemap-r15-{name}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir(&d).unwrap();
    d
}

/// Reports a reached phase of `test`: printed to stderr, and appended to a file under `%TEMP%/r15-phase-evidence` that
/// fixture cleanup never removes, one file per test run (review 65 C-B7). A failed write panics, so lost evidence is
/// reported, never hidden.
pub(crate) fn phase(test: &str, line: &str) {
    use std::io::Write;
    std::thread_local! {
        static FILE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    }
    let path = FILE.with_borrow_mut(|file| {
        file.get_or_insert_with(|| {
            let dir = std::env::temp_dir().join("r15-phase-evidence");
            std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("phase evidence {dir:?}: {e}"));
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            dir.join(format!("{test}-{}-{nanos}.txt", std::process::id()))
        })
        .clone()
    });
    eprintln!("{test}: {line}");
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| writeln!(file, "{line}"))
        .unwrap_or_else(|e| panic!("phase evidence {path:?}: {e}"));
}

/// Writes what a test observed, before it asserts, next to the fixture's inputs; a write error is ignored.
pub(crate) fn evidence(base: &Path, text: &str) {
    let _ = std::fs::write(base.join("evidence.txt"), text);
}

/// Sets a file's content while keeping its size and modification time, and checks that both were kept.
pub(crate) fn rewrite_same_stat(path: &Path, text: &str) {
    let before = std::fs::metadata(path).unwrap();
    std::fs::write(path, text).unwrap();
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(before.modified().unwrap())
        .unwrap();
    let after = std::fs::metadata(path).unwrap();
    assert_eq!(before.len(), after.len(), "{path:?}");
    assert_eq!(
        before.modified().unwrap(),
        after.modified().unwrap(),
        "{path:?}"
    );
}

/// The final component of the 8.3 short form of `path`, or its long name when it has none.
pub(crate) fn short_name(path: &Path) -> String {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut buf = vec![0u16; 1024];
    // SAFETY: wide is NUL-terminated and buf holds buf.len() writable u16s.
    let len = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetShortPathNameW(
            wide.as_ptr(),
            buf.as_mut_ptr(),
            buf.len() as u32,
        )
    } as usize;
    assert!(
        len > 0 && len < buf.len(),
        "GetShortPathNameW({path:?}): {}",
        std::io::Error::last_os_error()
    );
    let short = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]));
    short.file_name().unwrap().to_str().unwrap().to_string()
}

/// Sets the 8.3 short name of an owned fixture file or directory, or removes it when `name` is empty, through a
/// handle opened with DELETE access and FILE_FLAG_BACKUP_SEMANTICS; then checks the alias state the call left.
pub(crate) fn set_short_name(path: &Path, name: &str) {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_BACKUP_SEMANTICS, SetFileShortNameW,
    };

    let handle = std::fs::File::options()
        .access_mode(DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .unwrap();
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the owned fixture handle is open and wide is NUL-terminated.
    let result = unsafe { SetFileShortNameW(handle.as_raw_handle(), wide.as_ptr()) };
    assert_ne!(
        result,
        0,
        "SetFileShortNameW({path:?}, {name:?}): {}",
        std::io::Error::last_os_error()
    );
    drop(handle);
    let long = path.file_name().unwrap().to_str().unwrap();
    let expected = if name.is_empty() { long } else { name };
    let observed = short_name(path);
    assert!(
        observed.eq_ignore_ascii_case(expected),
        "{path:?} has short name {observed:?}, expected {expected:?}"
    );
}

/// S-X: one child test, named crate-relative as libtest names it (`watch::native::tests::…`), never with the crate
/// prefix `module_path!()` carries.
pub(crate) struct ChildCase {
    pub name: &'static str,
    pub id: &'static str,
}

/// One child run: the parent's binding record, the child's output files and its completion record. Its directory is
/// removed when the run is dropped by a passing test and kept (`retire_test_dir`) when the test is failing.
pub(crate) struct ChildRun {
    pub dir: PathBuf,
    pub filter: String,
    pub selector: String,
    pub nonce: String,
    pub exit: Option<i32>,
    pub timed_out: bool,
    pub stdout: String,
    pub stderr: String,
    pub evidence: PathBuf,
    /// A scenario child's directory is kept as its evidence; a harness control's is retired with its test.
    pub keep: bool,
}

impl Drop for ChildRun {
    fn drop(&mut self) {
        if !self.keep {
            crate::store::retire_test_dir(&self.dir);
        }
    }
}

impl ChildRun {
    /// The isolated result as the stage-3 record reports it: case, binding, nonce, exit, record and output.
    pub(crate) fn report(&self) -> String {
        format!(
            "{self:?}\n--- parent binding\n{}\n--- completion record\n{}",
            std::fs::read_to_string(self.dir.join("parent.txt")).unwrap_or_default(),
            std::fs::read_to_string(&self.evidence).unwrap_or_else(|e| format!("(none: {e})"))
        )
    }
}

impl std::fmt::Debug for ChildRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "child {} (selector {}, nonce {}): exit {:?}, timed out {}, evidence in {}\n--- stdout\n{}\n--- stderr\n{}",
            self.filter,
            self.selector,
            self.nonce,
            self.exit,
            self.timed_out,
            self.dir.display(),
            self.stdout,
            self.stderr
        )
    }
}

/// How long a parent waits for one child before it kills, reaps and fails it.
const CHILD_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// A fresh value for one invocation.
pub(crate) fn nonce() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::hash::RandomState::new().build_hasher();
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    );
    hasher.write_u32(std::process::id());
    format!("{:016x}", hasher.finish())
}

/// The source commit at invocation, as git reports it for this crate's directory.
pub(crate) fn source() -> String {
    std::process::Command::new("git")
        .args(["-C", env!("CARGO_MANIFEST_DIR"), "rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map_or_else(
            || "unknown".into(),
            |out| String::from_utf8_lossy(&out.stdout).trim().to_owned(),
        )
}

/// Runs `case` alone in a new process of this test binary.
pub(crate) fn run_child(case: &ChildCase) -> ChildRun {
    run_child_within(case, CHILD_WAIT)
}

/// `run_child` with its own bound on the wait for the child, for a child whose workload outlasts `CHILD_WAIT`.
pub(crate) fn run_child_within(case: &ChildCase, wait: std::time::Duration) -> ChildRun {
    let dir = temp_fixture(&format!("child-{}", case.id));
    let evidence = dir.join("record.txt");
    let mut run = spawn_child_within(case.name, case.name, &dir, &evidence, &nonce(), wait);
    run.keep = true;
    run
}

/// Runs this test binary with `--exact filter`, telling the child entry `selector`. The environment is set on this
/// command only; output goes to files from the start; the wait is bounded.
pub(crate) fn spawn_child(
    filter: &str,
    selector: &str,
    dir: &Path,
    evidence: &Path,
    nonce: &str,
) -> ChildRun {
    spawn_child_within(filter, selector, dir, evidence, nonce, CHILD_WAIT)
}

fn spawn_child_within(
    filter: &str,
    selector: &str,
    dir: &Path,
    evidence: &Path,
    nonce: &str,
    wait: std::time::Duration,
) -> ChildRun {
    let exe = std::env::current_exe().unwrap();
    let source = source();
    let args = [filter, "--exact", "--test-threads=1", "--nocapture"];
    let _ = std::fs::write(
        dir.join("parent.txt"),
        format!(
            "source: {source}\nexecutable: {}\nnonce: {nonce}\nfilter: {filter}\nselector: {selector}\nargs: {args:?}\nevidence: {}\n",
            exe.display(),
            evidence.display()
        ),
    );
    let (out, err) = (dir.join("stdout.txt"), dir.join("stderr.txt"));
    let mut child = {
        let mut command = std::process::Command::new(&exe);
        command
            .args(args)
            .env("PROVEMAP_TEST_CHILD", selector)
            .env("PROVEMAP_TEST_NONCE", nonce)
            .env("PROVEMAP_TEST_EVIDENCE", evidence)
            .env("PROVEMAP_TEST_SOURCE", &source)
            .stdin(std::process::Stdio::null())
            .stdout(std::fs::File::create(&out).unwrap())
            .stderr(std::fs::File::create(&err).unwrap());
        command.spawn().unwrap()
    };
    let deadline = std::time::Instant::now() + wait;
    let (status, timed_out) = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break (Some(status), false);
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            break (child.wait().ok(), true);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    let exit = status.and_then(|status| status.code());
    let _ = std::fs::write(
        dir.join("parent-exit.txt"),
        format!("exit: {exit:?}\ntimed out: {timed_out}\n"),
    );
    ChildRun {
        dir: dir.to_path_buf(),
        filter: filter.into(),
        selector: selector.into(),
        nonce: nonce.into(),
        exit,
        timed_out,
        stdout: std::fs::read_to_string(&out).unwrap_or_default(),
        stderr: std::fs::read_to_string(&err).unwrap_or_default(),
        evidence: evidence.to_path_buf(),
        keep: false,
    }
}

/// Accepts a child run only as proof that `case` ran and passed: exit 0, libtest reporting exactly that one test run
/// and passed, and a completion record naming the case, this invocation's nonce, another process and the parent's
/// source commit.
pub(crate) fn validate(case: &ChildCase, run: &ChildRun) -> Result<(), String> {
    if run.timed_out {
        return Err("the child overran its wait and was killed".into());
    }
    if run.exit != Some(0) {
        return Err(format!("exit {:?}", run.exit));
    }
    let passed = format!("test {} ... ok", case.name);
    if !run.stdout.lines().any(|line| line == "running 1 test")
        || run
            .stdout
            .lines()
            .filter(|line| line.starts_with("test ") && line.contains(" ... "))
            .count()
            != 1
        || !run.stdout.lines().any(|line| line == passed)
        || !run.stdout.contains("test result: ok. 1 passed; 0 failed")
    {
        return Err("libtest did not report exactly this one test run and passed".into());
    }
    let record = std::fs::read_to_string(&run.evidence)
        .map_err(|e| format!("no completion record at {}: {e}", run.evidence.display()))?;
    let field = |key: &str| {
        record
            .lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
            .unwrap_or_default()
            .to_owned()
    };
    let source = std::fs::read_to_string(run.dir.join("parent.txt"))
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("source: ").map(str::to_owned))
        })
        .unwrap_or_default();
    let pid = field("pid").parse::<u32>().ok();
    if field("case") != case.name
        || field("nonce") != run.nonce
        || pid.is_none_or(|pid| pid == std::process::id())
        || field("source") != source
    {
        return Err(format!(
            "the completion record does not prove this run: {record:?}"
        ));
    }
    if run.filter != case.name || run.selector != case.name {
        return Err(format!(
            "filter {} and selector {} do not both name {}",
            run.filter, run.selector, case.name
        ));
    }
    Ok(())
}

/// The crate-relative form of a `module_path!()`-based name: the crate component and its `::` removed.
pub(crate) fn crate_relative(full: &str) -> &str {
    full.split_once("::").map_or(full, |(_, rest)| rest)
}

/// A child entry's body: it runs only when the parent selected exactly `name`, and writes its completion record as
/// its last step, after every assertion of `body`.
pub(crate) fn child_entry(name: &str, full: &str, body: impl FnOnce()) {
    if std::env::var("PROVEMAP_TEST_CHILD").ok().as_deref() != Some(name) {
        return;
    }
    assert_eq!(
        crate_relative(full),
        name,
        "the declared child name drifted"
    );
    body();
    let var = |key| std::env::var(key).unwrap_or_default();
    std::fs::write(
        var("PROVEMAP_TEST_EVIDENCE"),
        format!(
            "case={name}\nnonce={}\npid={}\nsource={}\n",
            var("PROVEMAP_TEST_NONCE"),
            std::process::id(),
            var("PROVEMAP_TEST_SOURCE")
        ),
    )
    .unwrap();
}

/// Declares a child entry: an ordinary run of it is a dispatch-only empty pass with no coverage of its own.
macro_rules! child_test {
    ($name:ident, $declared:expr, $body:block) => {
        #[test]
        fn $name() {
            $crate::test_fixtures::child_entry(
                $declared,
                concat!(module_path!(), "::", stringify!($name)),
                || $body,
            );
        }
    };
}
pub(crate) use child_test;
