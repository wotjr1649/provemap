//! Generated comparisons exercise the real CLI without an oracle or network access.
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

mod support;
const COMMIT: &str = "0000000000000000000000000000000000000000";

struct Fixture {
    root: PathBuf,
    language: &'static str,
    good: String,
    bad: String,
}

impl Fixture {
    fn new(language: &'static str) -> Self {
        let _claim = support::claim_lock();
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "a1-verdict-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let root = support::unused(root);
        fs::create_dir_all(root.parent().unwrap()).unwrap();
        fs::create_dir(&root).unwrap();
        for name in ["home", "temp", "bin", "goldens/rust", "goldens/typescript"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        let tree = root.join("trees/sample").join(COMMIT);
        fs::create_dir_all(&tree).unwrap();
        let (file, mut source, kind) = if language == "rust" {
            (
                "src/lib.rs",
                "fn target() {}\nfn other() {}\nfn caller() {\n".to_owned(),
                "references",
            )
        } else {
            (
                "a.ts",
                "function target() {}\nfunction other() {}\nfunction caller() {\n".to_owned(),
                "calls",
            )
        };
        let target = source.find("target").unwrap();
        let other = source.find("other").unwrap();
        let mut good = String::from("{}\n");
        let mut bad = good.clone();
        for n in 0..1000 {
            let start = source.len();
            source.push_str("target();\n");
            let row = |at| {
                serde_json::json!({
                "path": file, "start": start, "end": start + 6,
                "kind": kind, "method_call": false, "external": false,
                "targets": [{"path": file, "start": at, "end": at + if at == target { 6 } else { 5 }}]
            }).to_string() + "\n"
            };
            good.push_str(&row(target));
            bad.push_str(&row(if n < 11 { other } else { target }));
        }
        source.push_str("}\n");
        let mut files = std::collections::BTreeMap::from([(file, source)]);
        if language == "rust" {
            files.insert(
                "Cargo.toml",
                "[package]\nname = 'a1-fixture'\nversion = '0.0.0'\nedition = '2021'\n".into(),
            );
        }
        let mut digest = blake3::Hasher::new();
        for (path, text) in files {
            fs::create_dir_all(tree.join(path).parent().unwrap()).unwrap();
            fs::write(tree.join(path), &text).unwrap();
            digest
                .update(format!("{} {path}\n", blake3::hash(text.as_bytes()).to_hex()).as_bytes());
        }
        let digest = digest.finalize().to_hex();
        fs::write(root.join("corpora.toml"), format!(
            "[[corpus]]\nid = 'sample'\nlanguage = '{language}'\nrepository = 'https://github.com/wotjr1649/provemap'\ncommit = '{COMMIT}'\ntree_digest = '{digest}'\nlicence = 'MIT'\nheld_out = false\nbatch = 2\nexecutes = []\nstripped = []\nreviewer = 'generated test fixture'\nreviewed = 2026-12-09\n"
        )).unwrap();
        Self {
            root,
            language,
            good,
            bad,
        }
    }

    fn run(&self, label: &str, ids: &[&str], golden: &str) -> Output {
        assert!(
            self.root.join("trees/sample").join(COMMIT).is_dir(),
            "fixture must never fetch"
        );
        fs::write(
            self.root
                .join(format!("goldens/{}/sample.jsonl", self.language)),
            golden,
        )
        .unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_provemap-eval"));
        child
            .current_dir(&self.root)
            .env_clear()
            .env("PATH", self.root.join("bin"))
            .env("HOME", self.root.join("home"))
            .env("USERPROFILE", self.root.join("home"))
            .env("APPDATA", self.root.join("home"))
            .env("LOCALAPPDATA", self.root.join("home"))
            .env("GH_CONFIG_DIR", self.root.join("home"))
            .env("TEMP", self.root.join("temp"))
            .env("TMP", self.root.join("temp"))
            .env("TMPDIR", self.root.join("temp"));
        if let Some(system_root) = std::env::var_os("SystemRoot") {
            child.env("SystemRoot", system_root);
        }
        let output = child
            .arg(format!("a1-{}", self.language))
            .args(ids)
            .arg("--corpora")
            .arg(self.root.join("corpora.toml"))
            .arg("--dest")
            .arg(self.root.join("trees"))
            .arg("--goldens")
            .arg(self.root.join("goldens"))
            .arg("--kinds")
            .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../eval/kinds.toml"))
            .arg("--misses")
            .arg(self.root.join("misses.jsonl"))
            .output()
            .unwrap();
        fs::write(self.root.join(format!("{label}.stdout")), &output.stdout).unwrap();
        fs::write(self.root.join(format!("{label}.stderr")), &output.stderr).unwrap();
        output
    }

    fn finish(self) {
        fs::remove_dir_all(&self.root).unwrap();
        assert!(!self.root.exists(), "successful fixture was retained");
    }
}

fn check_exit(language: &'static str) {
    let fixture = Fixture::new(language);
    let good = fixture.run("good", &["sample"], &fixture.good);
    assert!(good.status.success(), "known passing comparison failed");
    assert!(!String::from_utf8_lossy(&good.stdout).contains("FAILS"));
    let bad = fixture.run("bad", &["sample"], &fixture.bad);
    let text = String::from_utf8_lossy(&bad.stdout);
    assert!(text.contains(&format!("{language} (whole): precision >= 0.99: FAILS")));
    let misses = fs::read_to_string(fixture.root.join("misses.jsonl")).unwrap();
    let rows: Vec<serde_json::Value> = misses
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(rows.len(), 22);
    assert_eq!(
        rows.iter()
            .filter(|r| r["what"] == "wrong resolved")
            .count(),
        11
    );
    assert_eq!(rows.iter().filter(|r| r["what"] == "missed").count(), 11);
    assert!(!bad.status.success(), "a failing A1 gate returned success");
    fixture.finish();
}

#[test]
fn rust_a1_failure_has_nonzero_exit_and_retains_mismatches() {
    check_exit("rust");
}

#[test]
fn typescript_a1_failure_has_nonzero_exit_and_retains_mismatches() {
    check_exit("typescript");
}

#[test]
fn duplicate_a1_ids_are_rejected_before_evaluation() {
    let fixture = Fixture::new("rust");
    let output = fixture.run("duplicate", &["sample", "sample"], &fixture.good);
    assert!(
        !output.status.success(),
        "duplicate corpus IDs were accepted"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("duplicate corpus"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("provemap edges"));
    fixture.finish();
}

#[test]
fn empty_a1_ids_are_rejected_before_evaluation() {
    for language in ["rust", "typescript"] {
        let fixture = Fixture::new(language);
        let output = fixture.run("empty", &[], &fixture.good);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("required arguments"));
        assert!(output.stdout.is_empty());
        fixture.finish();
    }
}

/// A retained root whose name the earlier scheme would reuse (same process id and counter) is a setup collision, not a
/// result: a new fixture skips it and never touches it.
#[test]
fn a_retained_fixture_root_with_the_same_process_id_and_counter_does_not_break_a_new_fixture() {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(&base).expect("setup: base");
    let mut kept = vec![];
    let planting = support::claim_lock();
    for k in 0..64 {
        let p = base.join(format!("a1-verdict-{}-{k}", std::process::id()));
        match fs::create_dir(&p) {
            Ok(()) => {
                fs::write(p.join("sentinel.txt"), b"retained").expect("setup: sentinel");
                kept.push(p);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => panic!("setup: creating {}: {e}", p.display()),
        }
    }
    drop(planting);
    let fixture = Fixture::new("rust");
    assert!(fixture.root.is_dir() && !kept.contains(&fixture.root));
    for p in &kept {
        assert_eq!(
            fs::read(p.join("sentinel.txt")).unwrap(),
            b"retained",
            "{}",
            p.display()
        );
    }
    fixture.finish();
    for p in kept {
        fs::remove_dir_all(&p)
            .unwrap_or_else(|e| panic!("setup: removing the test's own root {}: {e}", p.display()));
    }
}
