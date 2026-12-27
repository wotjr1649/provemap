//! `--detail`: what is kept of each unseen question, and that nothing of one gets out by any other way. The runs are
//! whole `run`s in a child of the test binary, so that what reaches stdout and stderr is what a user would see.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use super::super::suite::{Call, load};
use super::super::{Options, evidence::Evidence, hidden, judge, run, scored};
use crate::serve::Scratch;

/// A record that cannot be written stops the run before the question it was for is asked.
#[test]
fn a_record_that_cannot_be_written_stops_the_run() {
    let dir = Scratch::new("test-unwritten").unwrap();
    let path = dir.0.join("detail.jsonl");
    std::fs::write(&path, "").unwrap();
    // opened for reading only
    let evidence = Evidence(std::fs::File::open(&path).unwrap());
    let mut q = super::question();
    q.group = "unseen".into();
    let mut asked = false;
    let call = |_: &Call| {
        asked = true;
        Ok(("s3cret".to_owned(), false))
    };
    let out = scored(&q, Some(&evidence), call, judge);
    let said = format!("{:#}", out.err().unwrap());
    assert!(said.contains("could not be written"), "{said}");
    assert!(!asked);
    // an error that was to be kept says it was not
    let lost = hidden(Some(&evidence), "it failed", &anyhow::anyhow!("s3cret"));
    let said = format!("{lost:#}");
    assert!(
        said.contains("could not be written") && !said.contains("s3cret"),
        "{said}"
    );
}

fn records_of(path: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(path).unwrap();
    assert!(text.ends_with('\n'), "{text}");
    text.lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
        .collect()
}

fn kinds(records: &[Value]) -> Vec<String> {
    records
        .iter()
        .map(|r| {
            let kind = r["record"].as_str().unwrap_or("?");
            match r["id"].as_str() {
                Some(id) => format!("{kind} {id}"),
                None => kind.to_owned(),
            }
        })
        .collect()
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Review 46, R46.1: a path can hold the name of a private file.
#[test]
fn a_refusal_of_the_detail_file_names_no_path() {
    let dir = Scratch::new("test-unnamed").unwrap();
    let there = dir.0.join("s3cretTree.toml");
    std::fs::write(&there, "keep me\n").unwrap();
    for (path, cause) in [
        (there.clone(), ErrorKind::AlreadyExists),
        (dir.0.join("s3cretFolder/detail.jsonl"), ErrorKind::NotFound),
    ] {
        let error = Evidence::create(&path, &dir.0, None).err().unwrap();
        let said = format!("{error:?}");
        assert!(!said.contains("s3cret"), "{said}");
        let io = error.root_cause().downcast_ref::<std::io::Error>();
        assert_eq!(io.map(std::io::Error::kind), Some(cause), "{said}");
    }
    assert_eq!(std::fs::read_to_string(&there).unwrap(), "keep me\n");
}

/// A work tree that holds a suite, and a folder apart from it.
fn work_tree(name: &str) -> Scratch {
    let dir = Scratch::new(name).unwrap();
    for sub in ["wt", "wt/.git", "wt/suite", "apart"] {
        std::fs::create_dir(dir.0.join(sub)).unwrap();
    }
    dir
}

/// Review 46, R46.2.
#[test]
fn a_refusal_deletes_nothing() {
    let dir = work_tree("test-undeleted");
    let suite = dir.0.join("wt/suite");
    // the record is the same file, which the system can say only once the file is there
    let both = dir.0.join("apart/both");
    let error = Evidence::create(&both, &suite, Some(&both)).err().unwrap();
    assert!(error.to_string().contains("same file"), "{error:#}");
    assert_eq!(std::fs::read(&both).unwrap(), b"");
    // what stands at a refused path is left as it is, and nothing is made in the work tree
    let there = dir.0.join("wt/there");
    std::fs::write(&there, "keep me\n").unwrap();
    assert!(Evidence::create(&there, &suite, None).is_err());
    assert_eq!(std::fs::read_to_string(&there).unwrap(), "keep me\n");
    let new = dir.0.join("wt/new");
    assert!(Evidence::create(&new, &suite, None).is_err());
    assert!(!new.exists());
}

/// Review 46, R46.2: a path that does not resolve is not one with no file.
#[test]
fn a_record_that_does_not_resolve_is_an_error() {
    let dir = work_tree("test-unresolved");
    let below = dir.0.join("apart/file");
    std::fs::write(&below, "").unwrap();
    let record = if cfg!(windows) {
        dir.0.join("apart/a<b")
    } else {
        below.join("under")
    };
    let detail = dir.0.join("apart/detail");
    let out = Evidence::create(&detail, &dir.0.join("wt/suite"), Some(&record));
    assert!(out.is_err_and(|e| format!("{e:#}").contains("--record")));
}

/// A question file of one question, whose id begins with the name of its tree.
fn question_file(tree: &str, repository: &str, group: &str) -> String {
    format!(
        "tree = \"{tree}\"\nrepository = \"{repository}\"\ncommit = \"{}\"\nlicence = \"MIT\"\ngroup = \"{group}\"\n\
         [[question]]\nid = \"{tree}1\"\ntype = \"Q1\"\nstep = 1\ntext = \"t\"\nquery = \"q\"\n\
         fact = [ {{ at = [\"a.rs:1\"], symbol = \"f\" }} ]\n",
        "0".repeat(40)
    )
}

/// A public suite and a private file, and the options of a run that stops before anything is asked.
fn unasked(name: &str) -> (Scratch, Options) {
    let dir = Scratch::new(name).unwrap();
    std::fs::create_dir(dir.0.join("suite")).unwrap();
    let public = question_file("pub", "r", "recorded");
    std::fs::write(dir.0.join("suite/pub.toml"), public).unwrap();
    let private = question_file("s3cretTree", "r", "unseen");
    std::fs::write(dir.0.join("unseen.toml"), private).unwrap();
    let options = Options {
        suite: dir.0.join("suite"),
        questions: vec![dir.0.join("unseen.toml")],
        repos: Vec::new(),
        bin: dir.0.join("no-provemap"),
        corpora: root().join("eval/corpora.toml"),
        step: None,
        not_worse_than: None,
        record: None,
        detail: None,
    };
    (dir, options)
}

/// Review 46, R46.3.
#[test]
fn a_repo_that_does_not_read_is_not_quoted_beside_a_private_file() {
    let (dir, mut o) = unasked("test-mapping");
    o.repos = vec!["s3cretTree".into()];
    let kept = dir.0.join("detail.jsonl");
    for detail in [None, Some(kept.clone())] {
        o.detail = detail;
        let error = run(&o).unwrap_err();
        let said = format!("{error:?}");
        assert!(
            !said.contains("s3cret") && said.contains("--detail"),
            "{said}"
        );
    }
    let records = records_of(&kept);
    let why = records.last().unwrap()["error"].as_str().unwrap();
    assert!(why.contains("--repo s3cretTree: expected"), "{why}");
    // without a private file it is told, as before
    o.questions.clear();
    o.detail = None;
    o.repos = vec!["broken".into()];
    let said = run(&o).unwrap_err().to_string();
    assert_eq!(said, "--repo broken: expected <tree>=<path>");
}

/// Review 46, R46.4: unseen questions come by `--questions` only.
#[test]
fn unseen_questions_in_the_suite_directory_are_refused_without_a_word_of_them() {
    let (dir, o) = unasked("test-inside");
    let file = o.suite.join("extra.toml");
    let whole = question_file("s3cretTree", "r", "unseen");
    let head = whole.split("[[question]]").next().unwrap().to_owned();
    let cases = [
        whole.clone(),
        // the group of the file, and a question of another
        format!("{whole}group = \"recorded\"\n"),
        // one unseen question in a file that is not of the group
        question_file("s3cretTree", "r", "recorded") + "group = \"unseen\"\n",
        head,
        // fails a check that would quote the id
        whole.replace("Q1", "s3cretType"),
        // a field that is not one, which the parser would quote
        format!("{whole}s3cretField = 1\n"),
        // the group written another way, and a question that does not pass the checks
        whole
            .replace("\"unseen\"", "\"\\u0075nseen\"")
            .replace("Q1", "s3cretType"),
    ];
    for text in cases {
        std::fs::write(&file, &text).unwrap();
        let error = load(&o.suite, &[]).err().unwrap_or_else(|| {
            panic!("taken: {text}");
        });
        let said = format!("{error:?}");
        assert!(!said.contains("s3cret"), "{said}");
        assert!(said.contains("--questions"), "{said}");
    }
    drop(dir);
}

/// Review 46, R46.8: what is wrong with a public file is told, also where it has the word.
#[test]
fn a_public_file_that_does_not_load_is_told_with_the_word_unseen_in_it() {
    let (dir, o) = unasked("test-comment");
    let public = "# Do not add unseen questions here\ntree = \"public\n";
    std::fs::write(o.suite.join("extra.toml"), public).unwrap();
    let said = format!("{:#}", load(&o.suite, &[]).err().unwrap());
    assert!(
        said.contains("extra.toml") && said.contains("TOML parse error"),
        "{said}"
    );
    drop(dir);
}

/// Review 46, R46.6: the child's side panics while it scores a reply.
#[test]
fn a_panic_on_an_unseen_reply_tells_only_that_it_happened_and_the_reply_is_kept() {
    const AT: &str = "PROVEMAP_EVAL_TEST_PANIC";
    const GROUP: &str = "PROVEMAP_EVAL_TEST_GROUP";
    if let Ok(at) = std::env::var(AT) {
        let at = PathBuf::from(at);
        let evidence = Evidence::create(&at, at.parent().unwrap(), None).unwrap();
        let mut q = super::question();
        q.group = std::env::var(GROUP).unwrap();
        let call = |_: &Call| Ok(("s3cretReply".to_owned(), false));
        let _ = scored(&q, Some(&evidence), call, |_, _, text, _| {
            panic!("cannot score {text}")
        });
        return;
    }
    let dir = Scratch::new("test-panic").unwrap();
    for group in ["unseen", "added"] {
        let kept = dir.0.join(group);
        let name = "questions::tests::detail::a_panic_on_an_unseen_reply_tells_only_that_it_happened_and_the_reply_is_kept";
        let out = Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--nocapture", "--test-threads=1"])
            .env(AT, &kept)
            .env(GROUP, group)
            .output()
            .unwrap();
        assert!(!out.status.success());
        let said = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        if group == "unseen" {
            assert!(
                !said.contains("s3cret") && said.contains("panicked"),
                "{said}"
            );
            let records = records_of(&kept);
            assert_eq!(kinds(&records), ["ask X1", "reply X1"]);
            assert_eq!(records[1]["text"], "s3cretReply");
        } else {
            // any other panic is told as usual
            assert!(said.contains("cannot score s3cretReply"), "{said}");
        }
    }
}

/// Review 46, R46.7.
#[test]
fn the_checks_and_the_public_texts_stay_in_their_order() {
    let (dir, mut o) = unasked("test-order");
    let held = crate::corpora::load(&o.corpora).unwrap();
    let held = held.iter().find(|c| c.held_out).unwrap();
    // a held-out tree is refused before a `--repo` is read
    let public = question_file("pub", &held.repository, "recorded");
    std::fs::write(o.suite.join("pub.toml"), public).unwrap();
    let questions = std::mem::take(&mut o.questions);
    o.repos = vec!["broken".into()];
    let said = format!("{:#}", run(&o).unwrap_err());
    assert!(
        said.starts_with("pub: ") && said.ends_with("is a held-out corpus"),
        "{said}"
    );
    // a step says all the public suite lacks, and of a private tree only that its `--repo` is missing
    let public = question_file("pub", "r", "recorded");
    std::fs::write(o.suite.join("pub.toml"), public).unwrap();
    o.questions = questions;
    o.repos.clear();
    o.step = Some(1);
    let said = format!("{:#}", run(&o).unwrap_err());
    for part in [
        "recorded: 1 of 31",
        "added: 0 of at least 12",
        "--repo pub=<path>",
        "--repo <tree>=<path> of a file given with --questions",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert!(!said.contains("s3cret"), "{said}");
    drop(dir);
}

#[cfg(windows)]
mod runs {
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::Duration;

    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};

    use super::super::super::score::{read, score};
    use super::super::super::suite::load;
    use super::super::super::{Options, run};
    use super::{kinds, records_of, root};
    use crate::serve::{Scratch, wait_within};

    const ARGS: &str = "PROVEMAP_EVAL_TEST_ARGS";
    /// Every invented text of an unseen question, its tree, its replies and its errors holds one of these.
    const SECRETS: [&str; 2] = ["s3cret", "5ec2e7"];
    /// What the stand-in server writes to stderr.
    const SERVER: &str = "s3cretServerStderr";

    /// The child's side of `Stand::run`; does nothing in an ordinary test run.
    #[test]
    fn child_run() {
        let Ok(args) = std::env::var(ARGS) else {
            return;
        };
        let args: Vec<String> = serde_json::from_str(&args).unwrap();
        let command = <Options as clap::Args>::augment_args(clap::Command::new("questions"));
        let matches = command.try_get_matches_from(args).unwrap();
        let options = <Options as clap::FromArgMatches>::from_arg_matches(&matches).unwrap();
        // as `main` shows an error
        if let Err(e) = run(&options) {
            eprintln!("Error: {e:?}");
            std::process::exit(1);
        }
    }

    struct Ran {
        ok: bool,
        stdout: String,
        stderr: String,
    }

    impl Ran {
        fn says_nothing_secret(&self) {
            for secret in SECRETS {
                assert!(!self.stdout.contains(secret), "stdout: {}", self.stdout);
                assert!(!self.stderr.contains(secret), "stderr: {}", self.stderr);
            }
        }
    }

    /// A directory with a tree of one commit, a question suite and a stand-in for the product: a batch file that
    /// writes its replies ahead of the calls.
    struct Stand {
        dir: Scratch,
        commit: String,
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=none"])
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn reply(id: usize, text: &str, is_error: bool) -> Value {
        json!({"jsonrpc":"2.0","id":id,
               "result":{"content":[{"type":"text","text":text}],"isError":is_error}})
    }

    impl Stand {
        fn new(name: &str) -> Stand {
            let dir = Scratch::new(&format!("test-detail-{name}")).unwrap();
            for sub in ["repo", "fake", "suite", "tmp"] {
                std::fs::create_dir(dir.0.join(sub)).unwrap();
            }
            let repo = dir.0.join("repo");
            std::fs::write(repo.join("a.rs"), "fn f() {}\n").unwrap();
            git(&repo, &["init", "--quiet"]);
            git(&repo, &["add", "a.rs"]);
            git(&repo, &["commit", "--quiet", "-m", "one"]);
            let commit = git(&repo, &["rev-parse", "HEAD"]);
            let stand = Stand { dir, commit };
            let script = [
                "@echo off",
                "if \"%~1\"==\"--version\" (echo provemap 0.0.0-stand-in& exit /b 0)",
                "if \"%~1\"==\"status\" (type \"%~dp0status.json\" & exit /b 0)",
                "echo asked> \"%~dp0asked\"",
                "type \"%~dp0stderr.txt\" 1>&2",
                "if exist \"%~dp0die\" exit /b 1",
                "type \"%~dp0replies.jsonl\"",
                // The calls are read to their end, so that writing them does not fail. A read of nothing can also be a
                // line's end that came by itself; only the end of the calls gives one after another.
                "set \"nothing=\"",
                ":read",
                "set \"line=\" & set /p line= && (set \"nothing=\" & goto read)",
                "set \"nothing=%nothing%.\"",
                "if not \"%nothing%\"==\"........\" goto read",
                "",
            ];
            stand.write("fake/provemap.cmd", &script.join("\r\n"));
            let ready =
                json!({"index_state":"ready","discovery_pending":false,"pending":{"count":0}});
            stand.write("fake/status.json", &ready.to_string());
            stand.write("fake/stderr.txt", &format!("{SERVER}\r\n"));
            stand.replies(&[]);
            stand
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.0.join(name)
        }

        fn write(&self, name: &str, text: &str) {
            std::fs::write(self.path(name), text).unwrap();
        }

        fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.path(name)).unwrap()
        }

        /// What the server answers, in the order of the calls.
        fn replies(&self, calls: &[Value]) {
            let hello = json!({"jsonrpc":"2.0","id":1,"result":{}});
            let lines = std::iter::once(&hello).chain(calls);
            let text: String = lines.map(|l| format!("{l}\n")).collect();
            self.write("fake/replies.jsonl", &text);
        }

        /// The head of a private file of unseen questions.
        fn private_head(&self, commit: &str, repository: &str) -> String {
            format!(
                "tree = \"s3cretTree\"\nrepository = \"{repository}\"\ncommit = \"{commit}\"\nlicence = \"MIT\"\ngroup = \"unseen\"\n"
            )
        }

        /// A private file of `n` questions, the second without a view.
        fn private(&self, n: usize) {
            let mut text = self.private_head(&self.commit, "s3cretRepository");
            for i in 1..=n {
                let view = if i == 2 { "" } else { "view = \"users\"\n" };
                text += &format!(
                    "[[question]]\nid = \"s3cretId{i}\"\ntype = \"Q1\"\nstep = 1\ntext = \"s3cretText?\"\nquery = \"s3cretQuery{i}\"\n{view}fact = [ {{ at = [\"s3cretFact.rs:3\"], symbol = \"s3cretSymbol\" }} ]\n"
                );
            }
            self.write("unseen.toml", &text);
        }

        /// The arguments every run takes; `repo` says whether the private tree is given.
        fn args(&self, repo: bool) -> Vec<String> {
            let at = |name: &str| self.path(name).to_string_lossy().into_owned();
            let corpora = root().join("eval/corpora.toml");
            let mut args: Vec<String> = [
                "questions",
                "--bin",
                &at("fake/provemap.cmd"),
                "--suite",
                &at("suite"),
                "--questions",
                &at("unseen.toml"),
                "--corpora",
                &corpora.to_string_lossy(),
            ]
            .map(str::to_owned)
            .into();
            if repo {
                args.push("--repo".into());
                args.push(format!("s3cretTree={}", at("repo")));
            }
            args
        }

        fn run(&self, args: &[String], more: &[&str]) -> Ran {
            let mut all = args.to_vec();
            all.extend(more.iter().map(|a| (*a).to_owned()));
            let tmp = self.path("tmp");
            let mut child = Command::new(std::env::current_exe().unwrap());
            if self.path("fake/full").exists() {
                child.env("PROVEMAP_EVAL_TEST_FULL", "1");
            }
            let out = child
                .args(["questions::tests::detail::runs::child_run", "--exact"])
                .args(["--nocapture", "--test-threads=1"])
                .env(ARGS, serde_json::to_string(&all).unwrap())
                .env("TEMP", &tmp)
                .env("TMP", &tmp)
                .current_dir(root())
                .output()
                .unwrap();
            // the run leaves no tree behind
            assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
            Ran {
                ok: out.status.success(),
                stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            }
        }

        fn records(&self, name: &str) -> Vec<Value> {
            records_of(&self.path(name))
        }
    }

    fn sha(path: &Path) -> String {
        Sha256::digest(std::fs::read(path).unwrap())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// The three kinds of reply: the text form, the JSON form (longer than a view's budget, with CRLF and letters
    /// outside ASCII) and a refusal of the tool.
    fn three_replies() -> [(String, bool); 3] {
        let text_form = "explore s3cretQuery1 view=users  graph 1, current\ns3cretFact.rs\n  s3cretSymbol  3  exact  s3cretSymbol()\ncomplete\n";
        let edge = json!({"direction":"in","status":"resolved",
                          "from":{"path":"s3cretFact.rs","span":{"start_line":3},"name":"s3cretSymbol"}});
        let json_form = json!({"target_resolution":{"status":"resolved"},"edges":[edge],
                               "truncated":false,"note":"é한\r\ns3cret".repeat(2_000)});
        [
            (text_form.to_owned(), false),
            (json_form.to_string(), false),
            ("s3cretRefusal: no such name".to_owned(), true),
        ]
    }

    /// CI run 52057462733: a pipe can hand `set /p` a line's end by itself, which it reads as nothing. The stand-in
    /// ended on that, and the next call could not be written.
    #[test]
    fn the_stand_in_is_still_there_after_a_lines_end_read_alone() {
        let stand = Stand::new("alone");
        let mut child = Command::new(stand.path("fake/provemap.cmd"))
            .arg("serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        child.stdin.as_mut().unwrap().write_all(b"\n").unwrap();
        // time in which the read is made and an ending would show
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(child.try_wait().unwrap(), None, "the stand-in ended");
        // and it ends when the calls do
        drop(child.stdin.take());
        let ended = wait_within(&mut child, Duration::from_secs(60)).unwrap();
        assert!(ended.success(), "{ended}");
    }

    #[test]
    fn the_kept_reply_scores_again_as_it_did_and_nothing_else_tells_of_it() {
        let stand = Stand::new("whole");
        stand.private(3);
        let replies = three_replies();
        let calls: Vec<Value> = (0..3)
            .map(|i| reply(i + 2, &replies[i].0, replies[i].1))
            .collect();
        stand.replies(&calls);
        // a question of the repository, whose tree is asked first
        let recorded = format!(
            "tree = \"pub\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\n[[question]]\nid = \"P1\"\ntype = \"Q1\"\nstep = 1\ntext = \"t\"\nquery = \"f\"\nfact = [ {{ at = [\"a.rs:1\"], symbol = \"f\" }} ]\n",
            stand.commit
        );
        stand.write("suite/pub.toml", &recorded);
        let mut args = stand.args(true);
        args.push("--repo".into());
        args.push(format!("pub={}", stand.path("repo").display()));
        let detail = stand.path("detail.jsonl").to_string_lossy().into_owned();
        let record = stand.path("record.toml").to_string_lossy().into_owned();
        let ran = stand.run(&args, &["--detail", &detail, "--record", &record]);
        assert!(ran.ok, "{}", ran.stderr);
        // the server of the other tree keeps its stderr, the one of the unseen questions does not
        assert_eq!(ran.stderr.matches(SERVER).count(), 1, "{}", ran.stderr);
        assert!(ran.stdout.contains("unseen questions_blake3 = "));
        let record = stand.read("record.toml");
        assert!(record.contains("[unseen_answers]"), "{record}");
        for secret in SECRETS {
            let shown = ran.stderr.replace(SERVER, "");
            assert!(!ran.stdout.contains(secret), "{}", ran.stdout);
            assert!(!shown.contains(secret), "{shown}");
            assert!(!record.contains(secret), "{record}");
        }

        let kept = stand.records("detail.jsonl");
        let order = [
            "start",
            "file",
            "ask s3cretId1",
            "reply s3cretId1",
            "score s3cretId1",
            "ask s3cretId2",
            "reply s3cretId2",
            "score s3cretId2",
            "ask s3cretId3",
            "reply s3cretId3",
            "score s3cretId3",
            "complete",
        ];
        assert_eq!(kinds(&kept), order);
        assert_eq!(kept[11]["questions"], 3);
        let start = &kept[0];
        assert_eq!(
            start["product_sha256"],
            sha(&stand.path("fake/provemap.cmd"))
        );
        let exe = std::env::current_exe().unwrap();
        assert_eq!(start["scorer_sha256"], sha(&exe));
        assert!(
            start["commits"].as_str().unwrap().contains("cannot"),
            "{start}"
        );
        assert_eq!(kept[1]["tree"], "s3cretTree");
        assert_eq!(kept[1]["commit"], stand.commit);
        let suites = load(&stand.path("suite"), &[stand.path("unseen.toml")]).unwrap();
        let unseen = &suites[1];
        assert_eq!(kept[1]["questions_blake3"], unseen.digest);
        for (i, q) in unseen.question.iter().enumerate() {
            let (ask, answer, told) = (&kept[2 + 3 * i], &kept[3 + 3 * i], &kept[4 + 3 * i]);
            assert_eq!(ask["tool"], q.call().tool);
            assert_eq!(ask["args"], q.call().args);
            assert_eq!(answer["text"], replies[i].0);
            assert_eq!(answer["is_error"], replies[i].1);
            let budget = answer["budget"].as_u64().unwrap();
            assert_eq!(budget, if i == 1 { 12_000 } else { 4_000 });
            let again = score(
                q,
                &read(
                    ask["tool"].as_str().unwrap(),
                    answer["text"].as_str().unwrap(),
                    answer["is_error"].as_bool().unwrap(),
                    usize::try_from(budget).unwrap(),
                ),
            );
            assert_eq!(told["verdict"], again.verdict.name(), "{told}");
            assert_eq!(told["found"], again.found);
            assert_eq!(told["wanted"], again.wanted);
            assert_eq!(told["note"], again.note);
        }
        assert_eq!(kept[10]["verdict"], "none");
    }

    #[test]
    fn a_run_that_breaks_off_keeps_what_was_asked_and_has_no_completion_mark() {
        let stand = Stand::new("break");
        stand.private(4);
        let error = json!({"jsonrpc":"2.0","id":4,"error":{"code":1,"message":"s3cretCallError"}});
        stand.replies(&[
            reply(2, "s3cretOne", false),
            reply(3, "s3cretTwo", false),
            error,
        ]);
        let detail = stand.path("detail.jsonl").to_string_lossy().into_owned();
        let ran = stand.run(&stand.args(true), &["--detail", &detail]);
        assert!(!ran.ok);
        ran.says_nothing_secret();
        assert!(
            ran.stderr.contains("the --detail file says why"),
            "{}",
            ran.stderr
        );
        assert!(!ran.stdout.contains("unseen:"), "{}", ran.stdout);
        let kept = stand.records("detail.jsonl");
        let order = [
            "start",
            "file",
            "ask s3cretId1",
            "reply s3cretId1",
            "score s3cretId1",
            "ask s3cretId2",
            "reply s3cretId2",
            "score s3cretId2",
            "ask s3cretId3",
            "error",
        ];
        assert_eq!(kinds(&kept), order);
        assert_eq!(kept[6]["text"], "s3cretTwo");
        let why = kept[9]["error"].as_str().unwrap();
        assert!(
            why.contains("s3cretCallError") && why.contains(SERVER),
            "{why}"
        );
        // without the option too
        let ran = stand.run(&stand.args(true), &[]);
        assert!(!ran.ok);
        ran.says_nothing_secret();
        assert!(
            ran.stderr.contains("--detail <file> says why"),
            "{}",
            ran.stderr
        );
    }

    #[test]
    fn no_setup_error_of_a_private_file_is_shown() {
        let stand = Stand::new("setup");
        let held = crate::corpora::load(&root().join("eval/corpora.toml")).unwrap();
        let held = held.iter().find(|c| c.held_out).unwrap().repository.clone();
        // what goes wrong, and what the private file says of it
        let cases: [(&str, &str); 5] = [
            ("load", "s3cretBroken"),
            ("held", "held-out"),
            ("repo", "--repo s3cretTree=<path> is needed"),
            ("commit", "5ec2e75ec2e7"),
            ("server", SERVER),
        ];
        // collected, so that one kind that gets out does not hide the next
        let mut wrong = Vec::new();
        for (case, why) in cases {
            stand.private(1);
            let _ = std::fs::remove_file(stand.path("fake/die"));
            match case {
                "load" => stand.write("unseen.toml", "text = \"s3cretBroken\n"),
                "held" => {
                    let text = stand.read("unseen.toml").replace("s3cretRepository", &held);
                    stand.write("unseen.toml", &text);
                }
                "commit" => {
                    let unknown = "5ec2e7".repeat(7)[..40].to_owned();
                    let text = stand.read("unseen.toml").replace(&stand.commit, &unknown);
                    stand.write("unseen.toml", &text);
                }
                "server" => stand.write("fake/die", ""),
                _ => {}
            }
            let detail = format!("{case}.jsonl");
            let path = stand.path(&detail).to_string_lossy().into_owned();
            for more in [&["--detail", &path][..], &[]] {
                let ran = stand.run(&stand.args(case != "repo"), more);
                let shown = format!("{}{}", ran.stdout, ran.stderr);
                if ran.ok
                    || !ran.stderr.contains("--detail")
                    || SECRETS.iter().any(|s| shown.contains(s))
                {
                    wrong.push(format!("{case} {more:?} shows: {}", ran.stderr));
                }
            }
            let kept = std::fs::read_to_string(stand.path(&detail)).unwrap_or_default();
            let last = kept.lines().last().unwrap_or_default();
            let last: Value = serde_json::from_str(last).unwrap_or_default();
            let said = last["error"].as_str().unwrap_or_default();
            if last["record"] != "error" || !said.contains(why) {
                wrong.push(format!("{case} keeps: {kept}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n---\n"));
    }

    /// A whole suite, so that a step is judged, which no answer meets; with the arguments to run it.
    fn judged(name: &str) -> (Stand, Vec<String>) {
        let stand = Stand::new(name);
        stand.private(10);
        // a whole suite, so that a step is judged
        let mut public = format!(
            "tree = \"pub\"\nrepository = \"r\"\ncommit = \"{}\"\nlicence = \"MIT\"\n",
            stand.commit
        );
        for i in 0..43 {
            let group = if i < 31 { "recorded" } else { "added" };
            let step = if i < 22 { 1 } else { 2 };
            public += &format!(
                "[[question]]\nid = \"P{i}\"\ngroup = \"{group}\"\ntype = \"Q1\"\nstep = {step}\ntext = \"t\"\nquery = \"f\"\nfact = [ {{ at = [\"a.rs:1\"], symbol = \"f\" }} ]\n"
            );
        }
        stand.write("suite/pub.toml", &public);
        let calls: Vec<Value> = (0..43)
            .map(|i| reply(i + 2, "s3cretReply", false))
            .collect();
        stand.replies(&calls);
        let mut args = stand.args(true);
        args.push("--repo".into());
        args.push(format!("pub={}", stand.path("repo").display()));
        (stand, args)
    }

    /// Nothing of a verdict: no table, no count, no record head, no step.
    fn tells_no_verdict(ran: &Ran) {
        for told in [
            "verdict",
            "correct",
            "questions_blake3",
            "status =",
            "step 1",
        ] {
            assert!(!ran.stdout.contains(told), "{}", ran.stdout);
        }
    }

    /// Review 46, R46.5.
    #[test]
    fn a_run_that_cannot_finish_is_not_complete_and_tells_no_verdict() {
        let (stand, args) = judged("late");
        let at = |name: &str| stand.path(name).to_string_lossy().into_owned();
        // the mark itself cannot be written
        stand.write("fake/full", "");
        let detail = at("full.jsonl");
        let ran = stand.run(&args, &["--step", "1", "--detail", &detail]);
        assert!(!ran.ok);
        assert!(
            ran.stderr.contains("could not be written"),
            "{}",
            ran.stderr
        );
        tells_no_verdict(&ran);
        let kept = stand.records("full.jsonl");
        assert_eq!(kept.last().unwrap()["record"], "score");
        std::fs::remove_file(stand.path("fake/full")).unwrap();
        // a directory stands where the record is to be
        let (detail, record) = (at("late.jsonl"), at("repo"));
        let more = ["--step", "1", "--detail", &detail, "--record", &record];
        let ran = stand.run(&args, &more);
        assert!(!ran.ok);
        tells_no_verdict(&ran);
        assert!(!ran.stderr.contains("is not met"), "{}", ran.stderr);
        let kept = stand.records("late.jsonl");
        assert_eq!(kept.last().unwrap()["record"], "score");
        // a run that is judged and not met is whole, and prints what it prints without the file
        let (detail, record) = (at("whole.jsonl"), at("record.toml"));
        let more = ["--step", "1", "--detail", &detail, "--record", &record];
        let ran = stand.run(&args, &more);
        assert!(!ran.ok);
        assert!(ran.stderr.contains("step 1 is not met"), "{}", ran.stderr);
        let plain = stand.run(&args, &["--step", "1", "--record", &record]);
        assert_eq!(
            ran.stdout, plain.stdout,
            "stderr with --detail: {}\nstderr without: {}",
            ran.stderr, plain.stderr
        );
        let kept = stand.records("whole.jsonl");
        assert_eq!(kept.last().unwrap()["record"], "complete");
        assert_eq!(kept.last().unwrap()["questions"], 10);
    }

    /// Review 46, R46.7: without `--detail` all is printed when it was, also where the record cannot be written.
    #[test]
    fn without_detail_a_record_that_cannot_be_written_changes_nothing_printed() {
        let (stand, args) = judged("plain");
        let at = |name: &str| stand.path(name).to_string_lossy().into_owned();
        let record = at("record.toml");
        let written = stand.run(&args, &["--step", "1", "--record", &record]);
        assert!(
            written.stdout.contains("status = \"step 1 not met\""),
            "stdout: {}\nstderr: {}",
            written.stdout,
            written.stderr
        );
        let record = at("repo");
        let unwritten = stand.run(&args, &["--step", "1", "--record", &record]);
        assert!(!unwritten.ok, "{}", unwritten.stderr);
        assert!(
            !unwritten.stderr.contains("is not met"),
            "{}",
            unwritten.stderr
        );
        assert_eq!(
            unwritten.stdout, written.stdout,
            "stderr with the record written: {}\nstderr without: {}",
            written.stderr, unwritten.stderr
        );
    }

    fn junction(link: &Path, target: &Path) {
        // `mklink` reads a `/` as a switch
        let native = |p: &Path| p.components().collect::<PathBuf>();
        let out = Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(native(link))
            .arg(native(target))
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J");
    }

    #[test]
    fn a_detail_file_that_is_not_new_and_apart_is_refused_before_anything_is_asked() {
        let stand = Stand::new("refused");
        stand.private(1);
        stand.replies(&[reply(2, "s3cretOne", false)]);
        // a work tree that holds the suite
        for sub in ["wt", "wt/.git", "wt/eval", "apart"] {
            std::fs::create_dir(stand.path(sub)).unwrap();
        }
        std::fs::rename(stand.path("suite"), stand.path("wt/eval/questions")).unwrap();
        junction(&stand.path("apart/into"), &stand.path("wt"));
        junction(&stand.path("apart/beside"), &stand.path("apart"));
        stand.write("there.jsonl", "keep me\n");
        let mut args = stand.args(true);
        let suite = args.iter().position(|a| a == "--suite").unwrap();
        args[suite + 1] = stand
            .path("wt/eval/questions")
            .to_string_lossy()
            .into_owned();
        let text = |p: PathBuf| p.to_string_lossy().into_owned();
        let at = |name: &str| text(stand.path(name));
        let record = at("apart/record.toml");
        let verbatim = format!(
            r"\\?\{}\new.jsonl",
            std::fs::canonicalize(stand.path("wt"))
                .unwrap()
                .to_string_lossy()
                .trim_start_matches(r"\\?\")
        );
        let refused = [
            at("there.jsonl"),
            at("THERE.JSONL"),
            at("wt/new.jsonl"),
            at("WT/EVAL/new.jsonl"),
            at("apart/../wt/new.jsonl"),
            verbatim,
            at("apart/into/new.jsonl"),
            record.clone(),
            at("APART/Record.toml"),
            at("apart/beside/record.toml"),
        ];
        for detail in &refused {
            let ran = stand.run(&args, &["--record", &record, "--detail", detail]);
            assert!(!ran.ok, "{detail}");
            ran.says_nothing_secret();
            assert!(!stand.path("fake/asked").exists(), "{detail}");
            assert_eq!(stand.read("there.jsonl"), "keep me\n", "{detail}");
            for new in ["wt/new.jsonl", "wt/eval/new.jsonl"] {
                assert!(!stand.path(new).exists(), "{detail}: {new}");
            }
            // where only the made file can say that it is the record, it is left, empty
            if let Ok(left) = std::fs::read(&record) {
                assert!(left.is_empty(), "{detail}");
                std::fs::remove_file(&record).unwrap();
            }
        }
        // and one apart from all of these is taken
        let ran = stand.run(&args, &["--detail", &at("apart/new.jsonl")]);
        assert!(ran.ok, "{}", ran.stderr);
        assert_eq!(
            stand.records("apart/new.jsonl").last().unwrap()["record"],
            "complete"
        );
    }
}
