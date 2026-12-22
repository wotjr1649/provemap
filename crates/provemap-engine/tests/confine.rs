//! Path confinement (architecture §10; acceptance A10) for each caller in plan step P2: the confined read, discovery,
//! updates by path and `fresh_paths`.

mod common;

use common::{indexer, put, tmp};
use provemap_engine::confine::{Refusal, Root, attribute_refusal, check_component};

#[test]
fn component_syntax_rules() {
    for ok in [
        "a.toy",
        "한글.md",
        ".gitignore",
        "COMMON.txt",
        "LPT10",
        "con-x.toy",
        "x.con",
    ] {
        assert_eq!(check_component(ok), Ok(()), "{ok}");
    }
    for (bad, why) in [
        ("", Refusal::Syntax),
        ("..", Refusal::Syntax),
        ("a*b", Refusal::Syntax),
        ("a\\b", Refusal::Syntax),
        ("a\u{1}", Refusal::Syntax),
        ("a.toy:stream", Refusal::StreamName),
        ("a.toy::$DATA", Refusal::StreamName),
        ("name.", Refusal::TrailingDotOrSpace),
        ("name ", Refusal::TrailingDotOrSpace),
        ("CON", Refusal::ReservedName),
        ("con.toy", Refusal::ReservedName),
        ("Nul.tar.gz", Refusal::ReservedName),
        ("COM0", Refusal::ReservedName),
        ("lpt9.x", Refusal::ReservedName),
        ("COM¹", Refusal::ReservedName),
        ("LPT³.toy", Refusal::ReservedName),
        ("CONIN$", Refusal::ReservedName),
        ("conout$.x", Refusal::ReservedName),
        ("AUX .toy", Refusal::ReservedName),
    ] {
        assert_eq!(check_component(bad), Err(why), "{bad:?}");
    }
}

/// A junction, a symbolic link and any other tag carry the same mark: the mark is refused, not the tag.
#[test]
fn attribute_words_and_reparse_tags() {
    const DIRECTORY: u32 = 0x10;
    const ARCHIVE: u32 = 0x20;
    const REPARSE_POINT: u32 = 0x400;
    const SYMLINK: u32 = 0xA000_000C;
    const MOUNT_POINT: u32 = 0xA000_0003;
    const UNKNOWN: u32 = 0x8000_7FFF;
    for (attributes, tag, want) in [
        (REPARSE_POINT, SYMLINK, Some(Refusal::ReparsePoint)),
        (
            REPARSE_POINT | DIRECTORY,
            MOUNT_POINT,
            Some(Refusal::ReparsePoint),
        ),
        (REPARSE_POINT, UNKNOWN, Some(Refusal::ReparsePoint)),
        // offline, recall on open, recall on data access
        (0x1000, 0, Some(Refusal::Placeholder)),
        (0x4_0000, 0, Some(Refusal::Placeholder)),
        (
            REPARSE_POINT | 0x40_0000,
            UNKNOWN,
            Some(Refusal::Placeholder),
        ),
        (ARCHIVE, 0, None),
        (DIRECTORY, 0, None),
    ] {
        assert_eq!(
            attribute_refusal(attributes, tag),
            want,
            "{attributes:#x} {tag:#x}"
        );
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use provemap_engine::confine::ReadError;
    use provemap_engine::discover::discover;
    use provemap_engine::fresh::read_fresh;
    use provemap_engine::store::Reader;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    fn verbatim(p: &Path) -> PathBuf {
        PathBuf::from(format!(r"\\?\{}", p.display()))
    }

    fn junction(link: &Path, target: &Path) {
        let out = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed: {out:?}");
    }

    /// A root with every kind of path §10 refuses, next to a directory outside it.
    fn hostile(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let base = tmp(name);
        let (root, outside, data) = (base.join("root"), base.join("outside"), base.join("data"));
        put(&outside, "secret.toy", "def secret\n");
        put(&root, "a.toy", "def a\nuse secret\n");
        put(&root, "sub/b.toy", "def b\n");
        junction(&root.join("linkdir"), &outside);
        junction(&root.join("jin"), &root.join("sub"));
        junction(&root.join("jout"), &outside);
        let v = verbatim(Root::new(&root).unwrap().path());
        for name in ["dot.toy.", "space.toy ", "CON.toy", "COM¹.toy", "nul"] {
            std::fs::write(v.join(name), "def bad\n").unwrap();
        }
        // an alternate data stream on a.toy
        std::fs::write(v.join("a.toy:hidden"), "def stream\n").unwrap();
        (root, outside, data)
    }

    /// Every hostile path a caller may name, with the refusal expected from a read.
    fn cases(root: &Path, outside: &Path) -> Vec<(String, Refusal)> {
        let r = Root::new(root).unwrap();
        let mut v: Vec<(String, Refusal)> = [
            // a link on the way is found before the final path is compared with the root
            ("linkdir/secret.toy", Refusal::ReparsePoint),
            ("jin/b.toy", Refusal::ReparsePoint),
            ("jout/secret.toy", Refusal::ReparsePoint),
            // a `.git` path through a link: an update takes its own route for these
            ("linkdir/.git", Refusal::ReparsePoint),
            ("dot.toy.", Refusal::TrailingDotOrSpace),
            ("space.toy ", Refusal::TrailingDotOrSpace),
            ("CON.toy", Refusal::ReservedName),
            ("COM¹.toy", Refusal::ReservedName),
            ("nul", Refusal::ReservedName),
            ("a.toy:hidden", Refusal::StreamName),
            ("sub/../a.toy", Refusal::Syntax),
            (r"\\server\share\a.toy", Refusal::UncOrDevice),
            (r"\\?\UNC\server\share\a.toy", Refusal::UncOrDevice),
            (r"\\.\C:\a.toy", Refusal::UncOrDevice),
            (
                r"\\?\GLOBALROOT\Device\HarddiskVolume1\a.toy",
                Refusal::UncOrDevice,
            ),
            (r"\\.\pipe\x", Refusal::UncOrDevice),
        ]
        .into_iter()
        .map(|(p, r)| (p.to_string(), r))
        .collect();
        v.push((
            outside.join("secret.toy").to_string_lossy().into_owned(),
            Refusal::OutsideRoot,
        ));
        v.push((
            r.path()
                .join("jout")
                .join("secret.toy")
                .to_string_lossy()
                .into_owned(),
            Refusal::ReparsePoint,
        ));
        v
    }

    fn read(root: &Root, path: &str) -> Result<String, Refusal> {
        let rel = root.to_rel(path)?;
        match root.read(&rel) {
            Ok(f) => Ok(f.rel),
            Err(ReadError::Refused(r)) => Err(r),
            Err(ReadError::Io(e)) => panic!("{path}: {e}"),
        }
    }

    #[test]
    fn the_confined_read_refuses_every_hostile_path() {
        let (root, outside, _) = hostile("confine_read");
        let r = Root::new(&root).unwrap();
        for (path, why) in cases(&root, &outside) {
            assert_eq!(read(&r, &path), Err(why), "{path}");
        }
        assert_eq!(read(&r, "a.toy"), Ok("a.toy".into()));
        // a \\?\ form of a local path is the same path
        let v = verbatim(&r.path().join("sub").join("b.toy"));
        assert_eq!(read(&r, &v.to_string_lossy()), Ok("sub/b.toy".into()));
        // case and backslashes as a Windows caller may write them
        assert_eq!(read(&r, r"SUB\B.TOY"), Ok("sub/b.toy".into()));
    }

    #[test]
    fn discovery_lists_no_hostile_path() {
        let (root, _, _) = hostile("confine_discover");
        let (files, skipped, _) = discover(&Root::new(&root).unwrap()).unwrap();
        let files: Vec<&str> = files.iter().map(|e| e.rel.as_str()).collect();
        assert_eq!(files, ["a.toy", "sub/b.toy"]);
        let mut expected = vec![
            ("CON.toy".to_string(), Refusal::ReservedName),
            ("COM¹.toy".to_string(), Refusal::ReservedName),
            ("dot.toy.".to_string(), Refusal::TrailingDotOrSpace),
            ("jin".to_string(), Refusal::ReparsePoint),
            ("jout".to_string(), Refusal::ReparsePoint),
            ("linkdir".to_string(), Refusal::ReparsePoint),
            ("nul".to_string(), Refusal::ReservedName),
            ("space.toy ".to_string(), Refusal::TrailingDotOrSpace),
        ];
        expected.sort();
        assert_eq!(skipped, expected);
    }

    #[test]
    fn updates_by_path_index_no_hostile_path() {
        let (root, outside, data) = hostile("confine_update");
        let mut ix = indexer(&root, &data);
        ix.sweep().unwrap();
        let before = common::dump(&data);
        // a path under a .git directory turns the update into a sweep; it is tried on its own below
        let (git, paths): (Vec<String>, Vec<String>) = cases(&root, &outside)
            .into_iter()
            .map(|(p, _)| p)
            .partition(|p| p.ends_with("/.git"));
        let report = ix.update(&paths).unwrap();
        assert_eq!(report.version, None, "{report:?}");
        // every path is reported, once per distinct path (the outside junction is named twice)
        let r = Root::new(&root).unwrap();
        let mut want: Vec<String> = paths
            .iter()
            .map(|p| r.to_rel(p).unwrap_or_else(|_| p.clone()))
            .collect();
        want.sort();
        want.dedup();
        let mut got: Vec<String> = report.skipped.iter().map(|(p, _)| p.clone()).collect();
        got.sort();
        assert_eq!(got, want, "{report:?}");
        assert_eq!(common::dump(&data), before);
        let report = ix.update(&git).unwrap();
        assert_eq!(report.version, None, "{report:?}");
        assert_eq!(common::dump(&data), before);
        let files: Vec<&str> = before.lines().filter(|l| l.starts_with("file\t")).collect();
        assert_eq!(files.len(), 2, "only a.toy and sub/b.toy: {before}");
    }

    #[test]
    fn fresh_paths_refuse_every_hostile_path() {
        let (root, outside, data) = hostile("confine_fresh");
        let mut ix = indexer(&root, &data);
        ix.sweep().unwrap();
        let r = Root::new(&root).unwrap();
        let mut reader = Reader::open(&data).unwrap();
        let cases = cases(&root, &outside);
        for chunk in cases.chunks(8) {
            let paths: Vec<String> = chunk.iter().map(|(p, _)| p.clone()).collect();
            let (a, f) = read_fresh(
                &mut reader,
                &r,
                &paths,
                None,
                Duration::from_secs(2),
                |_| Ok(()),
            )
            .unwrap();
            assert_eq!(a.reached, Some(true));
            let got: Vec<&str> = f.skipped.iter().map(|(_, why)| why.as_str()).collect();
            let want: Vec<&str> = chunk.iter().map(|(_, why)| why.as_str()).collect();
            assert_eq!(got, want, "{paths:?}");
        }
    }

    /// 8.3 aliases resolve to the long name, for every caller. TEMP is used because 8.3 names are often disabled on
    /// data volumes.
    #[test]
    fn short_names_resolve_to_long_names() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let base = std::env::temp_dir().join(format!("provemap-83-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, data) = (base.join("root"), base.join("data"));
        put(&root, "longfilename_alias.toy", "def long\n");
        let long: Vec<u16> = root
            .join("longfilename_alias.toy")
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        let mut buf = vec![0u16; 1024];
        // SAFETY: `long` is NUL-terminated and `buf` holds `buf.len()` u16s.
        let n = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetShortPathNameW(
                long.as_ptr(),
                buf.as_mut_ptr(),
                buf.len() as u32,
            )
        } as usize;
        assert!(n > 0 && n < buf.len());
        let short = PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
        let short_name = short.file_name().unwrap().to_string_lossy().into_owned();
        assert_ne!(
            short_name, "longfilename_alias.toy",
            "8.3 names are disabled on the TEMP volume"
        );

        let r = Root::new(&root).unwrap();
        assert_eq!(read(&r, &short_name), Ok("longfilename_alias.toy".into()));
        let mut ix = indexer(&root, &data);
        ix.update(std::slice::from_ref(&short_name)).unwrap();
        let d = common::raw_dump(&data);
        assert!(
            d.contains("\"longfilename_alias.toy\"") && !d.contains(&short_name),
            "{d}"
        );
        let mut reader = Reader::open(&data).unwrap();
        let (a, f) = read_fresh(
            &mut reader,
            &r,
            &[short_name],
            None,
            Duration::from_millis(200),
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!((a.reached, f.pending.len()), (Some(true), 0));
        assert_eq!(f.completion.index_state(), "building");
        drop((ix, reader));
        let _ = std::fs::remove_dir_all(&base);
    }
}
