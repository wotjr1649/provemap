//! `--detail`: what is kept of each unseen question, and that nothing of one gets out by any other way. The runs are
//! whole `run`s in a child of the test binary, so that what reaches stdout and stderr is what a user would see.

use super::super::{evidence::Evidence, hidden, scored};

/// A record that cannot be written stops the run before the question it was for is asked.
#[test]
fn a_record_that_cannot_be_written_stops_the_run() {
    let dir = crate::serve::Scratch::new("test-unwritten").unwrap();
    let path = dir.0.join("detail.jsonl");
    std::fs::write(&path, "").unwrap();
    // opened for reading only
    let evidence = Evidence(std::fs::File::open(&path).unwrap());
    let mut q = super::question();
    q.group = "unseen".into();
    let mut asked = false;
    let out = scored(&q, Some(&evidence), |_| {
        asked = true;
        Ok(("s3cret".to_owned(), false))
    });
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

#[cfg(windows)]
mod runs {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};

    use super::super::super::score::{read, score};
    use super::super::super::suite::load;
    use super::super::super::{Options, run};
    use crate::serve::Scratch;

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
                ":read",
                "set \"line=\" & set /p line= && goto read",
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
            let out = Command::new(std::env::current_exe().unwrap())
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
            let text = self.read(name);
            assert!(text.ends_with('\n'), "{text}");
            text.lines()
                .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
                .collect()
        }
    }

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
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
            "ask s3cretId2",
            "reply s3cretId2",
            "ask s3cretId3",
            "reply s3cretId3",
            "complete",
        ];
        assert_eq!(kinds(&kept), order);
        assert_eq!(kept[8]["questions"], 3);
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
            let (ask, answer) = (&kept[2 + 2 * i], &kept[3 + 2 * i]);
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
            assert_eq!(answer["verdict"], again.verdict.name(), "{answer}");
            assert_eq!(answer["found"], again.found);
            assert_eq!(answer["wanted"], again.wanted);
            assert_eq!(answer["note"], again.note);
        }
        assert_eq!(kept[7]["verdict"], "none");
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
            "ask s3cretId2",
            "reply s3cretId2",
            "ask s3cretId3",
            "error",
        ];
        assert_eq!(kinds(&kept), order);
        assert_eq!(kept[5]["text"], "s3cretTwo");
        let why = kept[7]["error"].as_str().unwrap();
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
            for new in ["wt/new.jsonl", "wt/eval/new.jsonl", "apart/record.toml"] {
                assert!(!stand.path(new).exists(), "{detail}: {new}");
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
