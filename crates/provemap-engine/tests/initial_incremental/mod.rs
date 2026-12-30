//! Change 0003, "Initial indexing in step 1d": after a first index on the initial-selection path, later updates must leave
//! the graph that a fresh full build of the same tree has. Without `index-diagnostics` the path holds only by construction;
//! with it the counters of every call prove it.

mod case;
#[cfg(feature = "index-diagnostics")]
mod composite;
#[cfg(feature = "index-diagnostics")]
mod proof;

use crate::common::put;
use case::{Call, Case, Stop, absent, against_fresh, append, copy_tree, engine, open, plants};
use provemap_engine::index::Invalidation;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// A case directory that this call makes. A process id can be used again, so a name that is taken gets the next free one:
/// what a failed run left is neither deleted nor read.
fn case_dir(case: &str) -> PathBuf {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("색인");
    std::fs::create_dir_all(&base).unwrap();
    let name = format!("initial-incremental-{case}-{}", std::process::id());
    let mut dir = base.join(&name);
    for next in 2.. {
        match std::fs::create_dir(&dir) {
            Ok(()) => break,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                dir = base.join(format!("{name}-{next}"));
            }
            Err(error) => panic!("{case}: invalid: making the case directory: {error}"),
        }
    }
    dir
}

/// The CI form: the case in this process, the path by construction only.
#[cfg(not(feature = "index-diagnostics"))]
fn here(name: &str, case: fn(&Path) -> Result<(), Stop>) {
    if let Err(stop) = case(&case_dir(name)) {
        panic!("{name}: {stop}");
    }
}

#[test]
fn synthetic() {
    #[cfg(not(feature = "index-diagnostics"))]
    here("synthetic", synthetic_case);
    #[cfg(feature = "index-diagnostics")]
    {
        if let Some((_, dir)) = proof::child() {
            return proof::in_child(&dir, synthetic_case);
        }
        let dir = case_dir("synthetic");
        let counted = proof::spawn("initial_incremental::synthetic", "case", &dir);
        // Control N3: the ordinary first build offered as a new-path build.
        let ordinary = &counted[&("first".to_owned(), "o".to_owned())];
        assert!(
            proof::check(ordinary, "new").is_err(),
            "invalid: N3 not detected"
        );
        println!("control N3: detected");
    }
}

/// Control N1: with invalidation reduced to the changed files, an added file must leave a stale link that the comparison
/// reports.
#[test]
fn mutant() {
    #[cfg(not(feature = "index-diagnostics"))]
    here("mutant", mutant_case);
    #[cfg(feature = "index-diagnostics")]
    {
        if let Some((_, dir)) = proof::child() {
            return proof::in_child(&dir, mutant_case);
        }
        proof::spawn("initial_incremental::mutant", "case", &case_dir("mutant"));
    }
}

fn synthetic_tree(tree: &Path) {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mixed-tier1");
    // a manifest the checkout must not take for its own carries this suffix in a fixture
    copy_tree(&fixture, tree, ".fixture");
    std::fs::remove_file(tree.join("mutations.json")).unwrap();
    put(tree, ".git/HEAD", "ref: refs/heads/a\n");
}

fn mutant_case(dir: &Path) -> Result<(), Stop> {
    let tree = dir.join("tree");
    synthetic_tree(&tree);
    let mut ix = open(&tree, &dir.join("n"), false);
    engine(
        "mutant",
        dir,
        "first",
        "n",
        &mut ix,
        Call::Rehash,
        Some("new"),
    )?;
    ix.invalidation = Invalidation {
        changed_files: true,
        names: false,
        exports: false,
        inputs: false,
        paths: false,
        targets: false,
        shares: false,
    };
    put(&tree, "missing.md", "# Title\n");
    let update = Call::Update(&["missing.md"]);
    engine("mutant", dir, "N1", "n", &mut ix, update, None)
        .map_err(|e| Stop::Invalid(format!("control N1: the update {e}")))?;
    let fresh = dir.join("fnew");
    absent(&fresh)?;
    let mut reference = open(&tree, &fresh, false);
    engine(
        "mutant",
        dir,
        "N1",
        "fnew",
        &mut reference,
        Call::Rehash,
        Some("new"),
    )?;
    let found = against_fresh(&dir.join("n"), &fresh)?;
    let stale = |(section, text): &(String, String)| {
        section == "dump" && text.contains("edge\t\"guide.md\"")
    };
    if !found.iter().any(stale) {
        return Err(Stop::Invalid("control N1 not detected".into()));
    }
    println!("control N1: detected");
    Ok(())
}

/// Replaces the one occurrence of `from`; anything else is an unmet precondition.
fn replace(tree: &Path, file: &str, from: &str, to: &str) -> Result<(), Stop> {
    let text = std::fs::read_to_string(tree.join(file)).unwrap();
    if text.matches(from).count() != 1 {
        return Err(Stop::Invalid(format!("{file}: not one {from:?}")));
    }
    put(tree, file, text.replace(from, to));
    Ok(())
}

fn rename(tree: &Path, from: &str, to: &str) {
    std::fs::create_dir_all(tree.join(to).parent().unwrap()).unwrap();
    std::fs::rename(tree.join(from), tree.join(to)).unwrap();
}

fn remove(tree: &Path, file: &str) {
    std::fs::remove_file(tree.join(file)).unwrap();
}

fn synthetic_case(dir: &Path) -> Result<(), Stop> {
    use Call::Update;

    synthetic_tree(&dir.join("tree"));
    let mut case = Case::start("synthetic", dir)?;
    let tree = case.tree.clone();
    let t = tree.as_path();
    let add = |file: &str, line: &str| append(&t.join(file), line);

    let util = "web/src/util.ts";
    replace(t, util, "function double", "function doubled")?;
    case.step("S1", Update(&[util]))?;
    put(t, "web/src/nowhere.ts", "export default 1;\n");
    put(t, "missing.md", "# Title\n");
    case.step("S2", Update(&["web/src/nowhere.ts", "missing.md"]))?;
    remove(t, "web/src/nowhere.ts");
    case.step("S3", Update(&["web/src/nowhere.ts"]))?;
    let barrel = ["web/src/barrel.ts", "web/src/barrel2.ts"];
    rename(t, barrel[0], barrel[1]);
    case.step("S4", Update(&barrel))?;
    let circle = ["src/circle.rs", "src/circle/mod.rs"];
    rename(t, circle[0], circle[1]);
    case.step("S5", Update(&circle))?;
    rename(t, util, "web/src/Util.ts");
    case.step("S6", Update(&[util, "web/src/Util.ts"]))?;
    let text = std::fs::read_to_string(t.join("src/util.rs")).unwrap();
    if text.contains('\r') {
        return Err(Stop::Invalid("src/util.rs already holds CR".into()));
    }
    put(t, "src/util.rs", text.replace('\n', "\r\n"));
    case.step("S7", Update(&["src/util.rs"]))?;
    put(t, "web/src/한글.ts", "export function han() {}\n");
    add("web/src/call.ts", "import { han } from \"./한글\"; han();");
    case.step("S8", Update(&["web/src/한글.ts", "web/src/call.ts"]))?;
    let han = ["web/src/한글.ts", "web/src/새이름.ts"];
    rename(t, han[0], han[1]);
    case.step("S9", Update(&han))?;
    replace(t, "web/tsconfig.json", ", \"x\": [\"src/util.ts\"]", "")?;
    case.step("S10", Update(&["web/tsconfig.json"]))?;
    replace(t, "Cargo.toml", "name = \"shapes\"", "name = \"shapes2\"")?;
    case.step("S11", Update(&["Cargo.toml"]))?;
    replace(t, "target.md", "# Start", "top\n# Finish")?;
    case.step("S12", Update(&["target.md"]))?;
    let jslib = "web/src/jslib.js";
    put(t, jslib, "export function fromJs() {}\n");
    let user = "import { fromJs } from \"./jslib\"; fromJs();\n";
    put(t, "web/src/use-js.ts", user);
    case.step("S13", Update(&[jslib, "web/src/use-js.ts"]))?;
    replace(t, jslib, "fromJs", "fromJs2")?;
    case.step("S14", Update(&[jslib]))?;
    add(".gitignore", "go/");
    case.step("S15", Update(&[".gitignore"]))?;
    replace(t, ".gitignore", "go/\n", "")?;
    case.step("S16", Update(&[".gitignore"]))?;
    case.reopen();
    let tier1 = [
        "js/app/shapes.js",
        "py/app/shapes.py",
        "go/app/shapes.go",
        "java/app/Circle.java",
    ];
    replace(t, tier1[0], "function helper(", "function helper2(")?;
    replace(t, tier1[1], "def helper(", "def helper2(")?;
    replace(t, tier1[2], "func helper(", "func helper2(")?;
    replace(t, tier1[3], "String describe(", "String describe2(")?;
    case.step("S17", Update(&tier1))?;
    add("src/lib.rs", "#[path = \"m\"] pub mod pathmod;");
    add("src/lib.rs", "use crate::pathmod as pathalias;");
    add("guide.md", "`shapes2::pathmod`");
    case.step("S18", Update(&["src/lib.rs", "guide.md"]))?;
    put(t, "src/m", "// empty module\n");
    case.step("S19", Update(&["src/m"]))?;
    rename(t, "src/m", "src/other");
    case.step("S20a", Update(&["src/m", "src/other"]))?;
    rename(t, "src/other", "src/m");
    case.step("S20b", Update(&["src/other", "src/m"]))?;
    remove(t, "src/m");
    case.step("S21a", Update(&["src/m"]))?;
    put(t, "src/M", "// different spelling\n");
    case.step("S21b", Update(&["src/M"]))?;
    let attribute = "#[path = \"../inputs/m.ts\"]";
    replace(t, "src/lib.rs", "#[path = \"m\"]", attribute)?;
    put(t, "inputs/m.ts", "// empty module\n");
    case.step("S22", Update(&["src/lib.rs", "inputs/m.ts"]))?;
    replace(t, ".git/HEAD", "refs/heads/a", "refs/heads/b")?;
    add("src/errors.rs", "pub fn after_head() {}");
    case.step("S23", Update(&["src/errors.rs"]))?;
    add("src/model.rs", "pub fn swept() {}");
    add("web/src/model.ts", "export const swept = 1;");
    add("guide.md", "swept");
    case.step("S24", Call::Sweep)?;
    add("src/reexp.rs", "pub fn rehashed() {}");
    case.step("S25", Call::Rehash)?;
    case.finish()?;
    plants(dir)
}
