//! Explicit refusals of every id-taking command for Markdown and legacy corpora (design 224 revision 4, section 5.2).
//!
//! Only the built provemap-eval binary is launched, on local synthetic lists. Each corpus has a pre-existing disposable
//! tree, so a fetch that a missing guard let through would take the offline "existing tree" branch and stop at the
//! digest check; the absolute paths of rust-analyzer and tsc do not exist. No other program is started.
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

mod support;

/// id, language, held out, commit character; legacy-style entries with arbitrary ids.
const LEGACY: &[(&str, &str, bool, char)] = &[
    ("rust-dev", "rust", false, '1'),
    ("rust-held", "rust", true, '2'),
    ("ts-dev", "typescript", false, '3'),
    ("ts-held", "typescript", true, '4'),
    ("sql-dev", "tsql", false, '5'),
];
const MARKDOWN: &[(&str, &str, bool, char)] = &[
    ("markdown-docs", "markdown", false, '6'),
    ("markdown-held", "markdown", true, '7'),
];

fn entry((id, language, held_out, n): &(&str, &str, bool, char)) -> String {
    let name = id.strip_prefix("markdown-").unwrap_or(id);
    format!(
        "[[corpus]]\nid = '{id}'\nlanguage = '{language}'\nrepository = 'https://github.com/o/{name}'\ncommit = '{}'\n\
         tree_digest = '{}'\nlicence = 'MIT'\nheld_out = {held_out}\nbatch = 2\nexecutes = []\nstripped = []\nreviewer = 'fixture'\n\
         reviewed = 2026-12-14\n",
        n.to_string().repeat(40),
        "b".repeat(64)
    )
}

struct Fixture {
    root: PathBuf,
    /// Every row that did not get the expected refusal; reported together by `finish`.
    failures: std::cell::RefCell<Vec<String>>,
}

impl Fixture {
    fn new() -> Self {
        let _claim = support::claim_lock();
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "corpus-roles-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // a path that exists (a leftover of an earlier process, perhaps with a reused process id) is skipped, never reused
        let root = support::unused(root);
        // as tests/a1_exit.rs: the fixture directory must be new, never a leftover of an earlier process
        fs::create_dir_all(root.parent().unwrap()).unwrap();
        fs::create_dir(&root).unwrap();
        let legacy: String = LEGACY.iter().map(entry).collect();
        let markdown: String = legacy.clone() + &MARKDOWN.iter().map(entry).collect::<String>();
        // a held-out corpus carrying history: loadable by the types, refused by the validator; the table attaches to
        // the entry before it, so that entry is written last
        let held_last: String = LEGACY
            .iter()
            .filter(|e| e.0 != "rust-held")
            .map(entry)
            .collect::<String>()
            + &entry(&LEGACY[1])
            + &format!(
                "[[corpus.history.endpoint]]\ncommit = '{}'\ntree_digest = '{}'\nlicence = 'MIT'\nexecutes = []\nstripped = []\n\
                 reviewer = 'fixture'\nreviewed = 2026-12-14\n",
                "9".repeat(40),
                "c".repeat(64)
            );
        fs::write(root.join("legacy.toml"), &legacy).unwrap();
        fs::write(root.join("markdown.toml"), markdown).unwrap();
        fs::write(root.join("history-held.toml"), held_last).unwrap();
        for (id, _, _, n) in LEGACY.iter().chain(MARKDOWN) {
            let tree = root.join("trees").join(id).join(n.to_string().repeat(40));
            fs::create_dir_all(&tree).unwrap();
            fs::write(tree.join("x.txt"), "disposable\n").unwrap();
        }
        Self {
            root,
            failures: Default::default(),
        }
    }

    fn path(&self, name: &str) -> String {
        self.root.join(name).to_string_lossy().into_owned()
    }

    /// An absolute path of a tool that does not exist and is never created.
    fn absent(&self, name: &str) -> String {
        let p = self.root.join("absent").join(name);
        assert!(!p.exists());
        p.to_string_lossy().into_owned()
    }

    fn run(&self, args: &[String]) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_provemap-eval"));
        child.current_dir(&self.root).env_clear();
        for key in ["SystemRoot", "TEMP", "TMP"] {
            if let Some(v) = std::env::var_os(key) {
                child.env(key, v);
            }
        }
        child.args(args).output().unwrap()
    }

    /// The arguments a command declares and no others (design section 5.2, "Command-valid argument sets").
    fn args(&self, command: &str, list: &str, ids: &[&str]) -> Vec<String> {
        let s = |x: &str| x.to_owned();
        let kinds = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../eval/kinds.toml");
        let common = [
            s("--corpora"),
            self.path(list),
            s("--dest"),
            self.path("trees"),
        ];
        let with_kinds = [
            s("--goldens"),
            self.path("goldens"),
            s("--kinds"),
            kinds.to_string_lossy().into_owned(),
        ];
        let mut a: Vec<String> = command.split(' ').map(s).collect();
        a.extend(ids.iter().map(|i| s(i)));
        match command {
            "fetch"
            | "history-replay"
            | "edit-cost-rust"
            | "differential-rust"
            | "differential-typescript" => {}
            "a1-rust" | "a1-typescript" => a.extend(with_kinds),
            "golden-rust" => {
                a.extend([
                    s("--rust-analyzer"),
                    self.absent("rust-analyzer.exe"),
                    s("--toolchain"),
                    s("none"),
                    s("--generated"),
                    s("2026-12-13"),
                ]);
                a.extend(with_kinds);
            }
            "golden-typescript" => {
                a.extend([
                    s("--tsc"),
                    self.absent("tsc.exe"),
                    s("--generated"),
                    s("2026-12-13"),
                ]);
                a.extend(with_kinds);
            }
            "freshness session" => a.extend([s("--out"), self.path("never-created")]),
            other => panic!("no argument set for {other}"),
        }
        a.extend(common);
        a
    }

    /// The command fails with status 1 (a usage error would be 2) and prints the refusal; a miss is recorded, not thrown.
    fn refuses(&self, command: &str, list: &str, ids: &[&str], expect: &str) {
        let out = self.run(&self.args(command, list, ids));
        let err = String::from_utf8_lossy(&out.stderr);
        let row = format!("{command} {ids:?} on {list}");
        if out.status.code() != Some(1) {
            self.failures.borrow_mut().push(format!(
                "{row}: status {:?}, not 1: {err}",
                out.status.code()
            ));
        } else if !err.contains(expect) {
            self.failures
                .borrow_mut()
                .push(format!("{row}: expected {expect:?} in {err}"));
        }
    }

    /// As `refuses` for a command line that needs extra arguments (a flag after the ids).
    fn refuses_args(&self, row: &str, args: &[String], expect: &str) {
        let out = self.run(args);
        let err = String::from_utf8_lossy(&out.stderr);
        if out.status.code() != Some(1) {
            self.failures.borrow_mut().push(format!(
                "{row}: status {:?}, not 1: {err}",
                out.status.code()
            ));
        } else if !err.contains(expect) || !out.stdout.is_empty() {
            self.failures
                .borrow_mut()
                .push(format!("{row}: expected {expect:?} and no stdout in {err}"));
        }
    }

    fn finish(self) {
        let failures = self.failures.take();
        fs::remove_dir_all(&self.root).unwrap();
        assert!(
            failures.is_empty(),
            "{} rows failed:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }
}

/// (command, the language-refusal text of an id that is the wrong language, the held-out text; \`{}\` is the id)
type Row = (&'static str, &'static str, &'static str);

const RUST_ONLY: &[Row] = &[
    (
        "golden-rust",
        "{} is not a Rust corpus",
        "{} is held out: its golden is generated only at P9 (spec A1)",
    ),
    (
        "a1-rust",
        "{} is not a rust corpus",
        "{} is held out: it is evaluated only at P9 with the owner's approval (spec A1)",
    ),
    (
        "edit-cost-rust",
        "{} is held out or not a Rust corpus",
        "{} is held out or not a Rust corpus",
    ),
    (
        "differential-rust",
        "{} is not a Rust corpus",
        "{} is held out: it is run only at P9 with the owner's approval (spec A2)",
    ),
];
const TYPESCRIPT_ONLY: &[Row] = &[
    (
        "a1-typescript",
        "{} is not a typescript corpus",
        "{} is held out: it is evaluated only at P9 with the owner's approval (spec A1)",
    ),
    (
        "differential-typescript",
        "{} is not a TypeScript corpus",
        "{} is held out: it is run only at P9 with the owner's approval (spec A2)",
    ),
];
/// `golden-typescript` is separate: its guards ran after the tsc version probe at the base (design section 5.1).
const GOLDEN_TS: Row = (
    "golden-typescript",
    "{} is not a TypeScript corpus",
    "{} is held out: its golden is generated only at P9 (spec A1)",
);

fn text(template: &str, id: &str) -> String {
    template.replace("{}", id)
}

#[test]
fn fetch_refuses_held_out_markdown_before_any_fetch() {
    let fx = Fixture::new();
    fx.refuses(
        "fetch",
        "markdown.toml",
        &["markdown-held"],
        "markdown-held is held out: it is fetched only with the owner's approval (--held-out-approved)",
    );
    fx.finish();
}

#[test]
fn fetch_refuses_held_out_legacy_corpora_as_before() {
    let fx = Fixture::new();
    fx.refuses(
        "fetch",
        "legacy.toml",
        &["rust-held"],
        "rust-held is held out: it is fetched only with the owner's approval (--held-out-approved)",
    );
    fx.finish();
}

#[test]
fn fetch_refuses_a_list_with_history_on_a_held_out_corpus() {
    let fx = Fixture::new();
    fx.refuses(
        "fetch",
        "history-held.toml",
        &["rust-dev"],
        "rust-held: history is refused on a held-out corpus",
    );
    fx.finish();
}

#[test]
fn old_guards_still_refuse_legacy_corpora() {
    let fx = Fixture::new();
    for (command, wrong_language, held) in RUST_ONLY.iter().chain(TYPESCRIPT_ONLY) {
        let (wrong, held_id) = if RUST_ONLY.iter().any(|r| r.0 == *command) {
            ("ts-dev", "rust-held")
        } else {
            ("rust-dev", "ts-held")
        };
        fx.refuses(
            command,
            "legacy.toml",
            &[wrong],
            &text(wrong_language, wrong),
        );
        fx.refuses(command, "legacy.toml", &[held_id], &text(held, held_id));
        fx.refuses(command, "legacy.toml", &["nope"], "nope is not listed");
    }
    fx.refuses(
        "freshness session",
        "legacy.toml",
        &["rust-held"],
        "rust-held is held out: the freshness comparison uses development corpora only",
    );
    fx.refuses(
        "freshness session",
        "legacy.toml",
        &["sql-dev"],
        "the freshness comparison covers Rust and TypeScript, not tsql",
    );
    fx.refuses(
        "freshness session",
        "legacy.toml",
        &["nope"],
        "nope is not listed",
    );
    fx.refuses(
        "a1-rust",
        "legacy.toml",
        &["rust-dev", "rust-dev"],
        "duplicate corpus IDs are not allowed",
    );
    fx.finish();
}

#[test]
fn markdown_corpora_meet_the_same_guards() {
    let fx = Fixture::new();
    for (command, wrong_language, held) in RUST_ONLY.iter().chain(TYPESCRIPT_ONLY) {
        fx.refuses(
            command,
            "markdown.toml",
            &["markdown-docs"],
            &text(wrong_language, "markdown-docs"),
        );
        fx.refuses(
            command,
            "markdown.toml",
            &["markdown-held"],
            &text(held, "markdown-held"),
        );
    }
    fx.refuses(
        "freshness session",
        "markdown.toml",
        &["markdown-held"],
        "markdown-held is held out: the freshness comparison uses development corpora only",
    );
    fx.refuses(
        "freshness session",
        "markdown.toml",
        &["markdown-docs"],
        "the freshness comparison covers Rust and TypeScript, not markdown",
    );
    fx.finish();
}

#[test]
fn golden_typescript_checks_every_requested_id_before_it_starts_tsc() {
    // legacy-only list: it loads at the base, where the version probe came first, so this is the control that can fail
    let fx = Fixture::new();
    let (command, wrong_language, held) = GOLDEN_TS;
    fx.refuses(
        command,
        "legacy.toml",
        &["rust-dev"],
        &text(wrong_language, "rust-dev"),
    );
    fx.refuses(command, "legacy.toml", &["ts-held"], &text(held, "ts-held"));
    fx.refuses(command, "legacy.toml", &["nope"], "nope is not listed");
    for ids in [
        ["rust-dev", "ts-dev", "ts-dev"],
        ["ts-dev", "rust-dev", "ts-dev"],
        ["ts-dev", "ts-dev", "rust-dev"],
    ] {
        fx.refuses(
            command,
            "legacy.toml",
            &ids,
            "rust-dev is not a TypeScript corpus",
        );
    }
    // valid ids still reach the single version probe, which fails on the absent path
    fx.refuses(command, "legacy.toml", &["ts-dev"], "running tsc --version");
    fx.refuses(
        command,
        "legacy.toml",
        &["ts-dev", "ts-dev"],
        "running tsc --version",
    );
    fx.finish();
}

#[test]
fn golden_typescript_refuses_markdown_corpora() {
    // a list with Markdown entries fails to load at the base, before any guard: red for that reason only
    let fx = Fixture::new();
    let (command, wrong_language, held) = GOLDEN_TS;
    fx.refuses(
        command,
        "markdown.toml",
        &["markdown-docs"],
        &text(wrong_language, "markdown-docs"),
    );
    fx.refuses(
        command,
        "markdown.toml",
        &["markdown-held"],
        &text(held, "markdown-held"),
    );
    fx.finish();
}

#[test]
fn every_command_is_classified() {
    let fx = Fixture::new();
    let names = |args: &[&str]| -> BTreeSet<String> {
        let out = fx.run(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let section = text
            .split("Commands:\n")
            .nth(1)
            .expect("a Commands section")
            .to_owned();
        section
            .lines()
            .take_while(|l| !l.trim().is_empty())
            .filter(|l| l.starts_with("  ") && !l.starts_with("   "))
            .map(|l| l.split_whitespace().next().unwrap().to_owned())
            .collect()
    };
    let covered_top: BTreeSet<String> = RUST_ONLY
        .iter()
        .chain(TYPESCRIPT_ONLY)
        .map(|r| r.0.to_owned())
        .chain([
            "fetch".to_owned(),
            "history-replay".to_owned(),
            "markdown-replay".to_owned(),
            GOLDEN_TS.0.to_owned(),
        ])
        .collect();
    // `questions` and `cost` read the trees their question files name, by local clone, and no pin of the corpus list.
    let exempt_top =
        ["cost", "fetch-candidate", "freshness", "help", "questions"].map(String::from);
    let want: BTreeSet<String> = covered_top.iter().cloned().chain(exempt_top).collect();
    assert_eq!(
        names(&["--help"]),
        want,
        "an unclassified top-level command"
    );
    // This offline command takes its complete pin list from the sealed development fixture.
    for arg in [
        "markdown-held",
        "markdown-docs",
        "--held-out-approved",
        "--corpora",
        "--pin",
    ] {
        let out = fx.run(&["markdown-replay".into(), arg.into()]);
        assert_eq!(out.status.code(), Some(2), "accepted input override {arg}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("unexpected argument"));
    }
    let want_nested: BTreeSet<String> = ["session", "probe", "help"]
        .map(String::from)
        .into_iter()
        .collect();
    assert_eq!(
        names(&["freshness", "--help"]),
        want_nested,
        "an unclassified freshness command"
    );
    fx.finish();
}

/// `fetch --pin` and `history-replay`: every refusal that precedes any download. Each corpus has a pre-existing tree for
/// every pin (see the module comment), so a guard that regressed would reach the existing-tree branch, never the network.
#[test]
fn history_commands_refuse_before_any_fetch() {
    let fx = Fixture::new();
    for (list, id, held) in [
        ("markdown.toml", "markdown-held", true),
        ("legacy.toml", "rust-held", true),
        ("markdown.toml", "markdown-docs", false),
        ("legacy.toml", "rust-dev", false),
    ] {
        let expect = if held {
            format!("{id} is held out: its history is never replayed")
        } else {
            format!("{id} has no history pairs")
        };
        fx.refuses("history-replay", list, &[id], &expect);
    }
    fx.refuses(
        "history-replay",
        "markdown.toml",
        &["nope"],
        "nope is not listed",
    );
    // every id and commit of a pin row has a disposable local tree with a wrong digest, so that even a guard that
    // regressed would find an existing tree and stop at the digest check, never reach a download
    let pin = |ids: &[&str], list: &str, commit: &str, extra: &[&str]| -> Vec<String> {
        for id in ids {
            let tree = fx.root.join("trees").join(id).join(commit);
            fs::create_dir_all(&tree).expect("setup: tree");
            fs::write(tree.join("x.txt"), "disposable\n").expect("setup: file");
        }
        let mut a = fx.args("fetch", list, ids);
        a.extend(["--pin".to_owned(), commit.to_owned()]);
        a.extend(extra.iter().map(|s| s.to_string()));
        a
    };
    let (docs, dev, held_commit) = ("6".repeat(40), "1".repeat(40), "7".repeat(40));
    fx.refuses_args(
        "two ids",
        &pin(&["markdown-docs", "rust-dev"], "markdown.toml", &docs, &[]),
        "--pin takes exactly one corpus id",
    );
    fx.refuses_args(
        "unknown id",
        &pin(&["nope"], "markdown.toml", &docs, &[]),
        "nope is not listed",
    );
    for extra in [&[][..], &["--held-out-approved"][..]] {
        fx.refuses_args(
            "held-out Markdown",
            &pin(&["markdown-held"], "markdown.toml", &held_commit, extra),
            "markdown-held is held out: --pin serves development corpora only",
        );
        fx.refuses_args(
            "held-out legacy",
            &pin(&["rust-held"], "legacy.toml", &"2".repeat(40), extra),
            "rust-held is held out: --pin serves development corpora only",
        );
    }
    fx.refuses_args(
        "a pin of another entry",
        &pin(&["markdown-docs"], "markdown.toml", &held_commit, &[]),
        &format!("markdown-docs does not pin {held_commit}"),
    );
    fx.refuses_args(
        "upper case",
        &pin(&["markdown-docs"], "markdown.toml", &"A".repeat(40), &[]),
        &format!("{} is not a full lowercase commit SHA", "A".repeat(40)),
    );
    // an own pin reaches the digest check of the existing tree and stops there, without a download
    fx.refuses_args(
        "a pre-created tree with another digest",
        &pin(&["rust-dev"], "legacy.toml", &dev, &[]),
        "differs from the listed",
    );
    fx.finish();
}

/// The gate of the TypeScript matrix is the exit code: a must-fail switch that fails no seed has to fail the command. Rule 6,
/// asserted silent, is the control on the same tree and seed.
#[test]
fn a_must_fail_rule_that_fails_no_seed_exits_non_zero() {
    let fx = Fixture::new();
    let (commit, source) = ("8".repeat(40), "export const a = 1;\n");
    let tree = fx.root.join("trees/ts-matrix").join(&commit);
    fs::create_dir_all(&tree).unwrap();
    fs::write(tree.join("a.ts"), source).unwrap();
    let file = format!("{} a.ts\n", blake3::hash(source.as_bytes()).to_hex());
    let list = entry(&("ts-matrix", "typescript", false, '8')).replace(
        &"b".repeat(64),
        blake3::hash(file.as_bytes()).to_hex().as_str(),
    );
    fs::write(fx.root.join("matrix.toml"), list).unwrap();
    let run = |rule: &str| {
        let mut args = fx.args("differential-typescript", "matrix.toml", &["ts-matrix"]);
        args.extend(["--mutation", "--rule", rule, "--seeds", "1"].map(String::from));
        fx.run(&args)
    };
    let silent = run("6");
    assert!(silent.status.success(), "{silent:?}");
    let must = run("2");
    assert_eq!(must.status.code(), Some(1), "{must:?}");
    let stderr = String::from_utf8_lossy(&must.stderr);
    assert!(
        stderr.contains("rule 2 must fail a seed and none did"),
        "{stderr}"
    );
    fx.finish();
}

#[test]
fn pin_and_alt_are_mutually_exclusive() {
    let fx = Fixture::new();
    let mut a = fx.args("fetch", "legacy.toml", &["rust-dev"]);
    a.extend(["--pin".to_owned(), "1".repeat(40), "--alt".to_owned()]);
    let out = fx.run(&a);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot be used with"));
    fs::remove_dir_all(&fx.root).unwrap();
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
        let p = base.join(format!("corpus-roles-{}-{k}", std::process::id()));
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
    let fx = Fixture::new();
    assert!(fx.root.is_dir() && !kept.contains(&fx.root));
    for p in &kept {
        assert_eq!(
            fs::read(p.join("sentinel.txt")).unwrap(),
            b"retained",
            "{}",
            p.display()
        );
    }
    fs::remove_dir_all(&fx.root).unwrap();
    for p in kept {
        fs::remove_dir_all(&p)
            .unwrap_or_else(|e| panic!("setup: removing the test's own root {}: {e}", p.display()));
    }
}
