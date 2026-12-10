//! A1 venue calibrations K0, K1, K2 and C1 (A1 §10; stage-4 A1 plan r2, S5). Each runs once, explicitly; a failure
//! keeps A1 unavailable and goes to the owner.

use super::*;
use crate::test_fixtures::{set_short_name, short_name, temp_fixture};
use std::fs::File;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

pub(crate) const NOT_FOUND: i32 = 0xC000_0034_u32 as i32;
pub(crate) const REPARSE_ENCOUNTERED: i32 = 0xC000_050B_u32 as i32;

pub(crate) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// A directory handle as O1 opens one: list and attribute access, no reparse following.
fn dir(path: &Path) -> File {
    std::fs::OpenOptions::new()
        .access_mode(nt::LIST_DIRECTORY | nt::READ_ATTRIBUTES | nt::SYNCHRONIZE)
        .share_mode(7)
        .custom_flags(0x0200_0000 | 0x0020_0000)
        .open(path)
        .unwrap()
}

pub(crate) fn file_id(path: &Path) -> [u8; 16] {
    crate::watch::file_id_info(&dir(path))
        .unwrap()
        .FileId
        .Identifier
}

/// Makes the empty directory `link` a junction to `target` (no privilege needed).
pub(crate) fn junction(link: &Path, target: &Path) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    std::fs::create_dir(link).unwrap();
    let substitute = units(&format!("\\??\\{}", target.display()));
    let print = units(&target.display().to_string());
    let mut path_buffer = substitute.clone();
    path_buffer.push(0);
    path_buffer.extend(&print);
    path_buffer.push(0);
    let mut data = vec![];
    let reparse_len = 8 + 2 * path_buffer.len();
    data.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    data.extend((reparse_len as u16).to_le_bytes());
    data.extend(0u16.to_le_bytes());
    data.extend(0u16.to_le_bytes());
    data.extend(((2 * substitute.len()) as u16).to_le_bytes());
    data.extend(((2 * substitute.len() + 2) as u16).to_le_bytes());
    data.extend(((2 * print.len()) as u16).to_le_bytes());
    for unit in path_buffer {
        data.extend(unit.to_le_bytes());
    }
    let handle = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(0x0200_0000 | 0x0020_0000)
        .open(link)
        .unwrap();
    let mut returned = 0u32;
    // SAFETY: `data` is a complete REPARSE_DATA_BUFFER of its length; the handle is open for writing.
    let ok = unsafe {
        DeviceIoControl(
            handle.as_raw_handle(),
            FSCTL_SET_REPARSE_POINT,
            data.as_ptr().cast(),
            data.len() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    assert_ne!(
        ok,
        0,
        "FSCTL_SET_REPARSE_POINT: {}",
        std::io::Error::last_os_error()
    );
}

/// K0: V-H on this venue, three checks.
#[test]
#[ignore = "A1 calibration K0: run explicitly"]
fn a1_k0_hro_resolves_in_the_handle_directory() {
    let base = temp_fixture("a1-k0");
    let h_path = base.join("h-dir-longname");
    std::fs::create_dir_all(&h_path).unwrap();
    let stable = h_path.join("stable-longname.toy");
    std::fs::write(&stable, "def a\n").unwrap();
    set_short_name(&stable, "STABLK0.TOY");
    let h = dir(&h_path);
    // (i) long name, 8.3 name and a case variant found; a missing name not found.
    let short = short_name(&stable);
    for name in ["stable-longname.toy", short.as_str(), "STABLE-LONGNAME.TOY"] {
        let opened = hro(&h, &units(name));
        println!("K0 (i) {name}: {:?}", opened.as_ref().err());
        assert!(opened.is_ok(), "K0 (i) {name}: {:?}", opened.err());
    }
    let missing = hro(&h, &units("missing-longname.toy")).err();
    println!("K0 (i) missing: {missing:?}");
    assert_eq!(missing, Some(NOT_FOUND));
    // (ii) H renamed; a new directory at its old path lacks the distinguishing file; HRO still resolves in H's object.
    std::fs::write(h_path.join("only-here.toy"), "def b\n").unwrap();
    let moved = base.join("h-moved-longname");
    std::fs::rename(&h_path, &moved).unwrap();
    std::fs::create_dir(&h_path).unwrap();
    let found = hro(&h, &units("only-here.toy"));
    println!("K0 (ii): {:?}", found.as_ref().err());
    assert!(found.is_ok(), "K0 (ii): {:?}", found.err());
    drop(h);
    // (iii) a junction component fails with STATUS_REPARSE_POINT_ENCOUNTERED or yields the junction object itself.
    let target = base.join("target-longname");
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("behind.toy"), "def c\n").unwrap();
    let link = base.join("junction-longname");
    junction(&link, &target);
    let parent = dir(&base);
    let opened = nt::open(
        &parent,
        &units("junction-longname"),
        nt::LIST_DIRECTORY | nt::READ_ATTRIBUTES | nt::SYNCHRONIZE,
        0x1,
    );
    match opened {
        Err(status) => {
            println!("K0 (iii): status {status:#x}");
            assert_eq!(status, REPARSE_ENCOUNTERED, "K0 (iii)");
        }
        Ok(object) => {
            let got = crate::watch::file_id_info(&object)
                .unwrap()
                .FileId
                .Identifier;
            println!(
                "K0 (iii): opened {got:02x?}; junction {:02x?}; target {:02x?}",
                file_id(&link),
                file_id(&target)
            );
            assert_eq!(
                got,
                file_id(&link),
                "K0 (iii): not the junction object itself"
            );
            assert_ne!(got, file_id(&target), "K0 (iii): the target was reached");
        }
    }
    drop(parent);
    std::fs::remove_dir(&link).unwrap();
    crate::store::retire_test_dir(&base);
}

/// K1: V-L. 1,000 HROs each for a stable long name, its 8.3 name and a case variant during 10,000 churn operations on
/// other names of a 1,000-entry directory.
#[test]
#[ignore = "A1 calibration K1: run explicitly"]
fn a1_k1_hro_finds_a_stable_name_during_churn() {
    let base = temp_fixture("a1-k1");
    std::fs::create_dir_all(&base).unwrap();
    for i in 0..999 {
        std::fs::write(base.join(format!("churn-entry-{i:04}.toy")), "").unwrap();
    }
    let stable = base.join("stable-k1-longname.toy");
    std::fs::write(&stable, "def a\n").unwrap();
    set_short_name(&stable, "STABLK1.TOY");
    let short = short_name(&stable);
    let h = dir(&base);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let ops = std::sync::atomic::AtomicUsize::new(0);
    let failures = std::thread::scope(|scope| {
        let churn = scope.spawn(|| {
            for i in 0..10_000usize {
                let a = base.join(format!("churn-entry-{:04}.toy", i % 999));
                let b = base.join(format!("churn-moved-{:04}.toy", i % 999));
                match i % 3 {
                    0 => {
                        let _ = std::fs::remove_file(&a);
                    }
                    1 => {
                        let _ = std::fs::write(&a, "");
                    }
                    _ => {
                        let _ = std::fs::rename(&a, &b).and_then(|()| std::fs::rename(&b, &a));
                    }
                }
                ops.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        let mut failures = vec![];
        for round in 0..1_000 {
            for name in [
                "stable-k1-longname.toy",
                short.as_str(),
                "STABLE-K1-LONGNAME.TOY",
            ] {
                if let Err(status) = hro(&h, &units(name)) {
                    failures.push((round, name.to_string(), status));
                }
            }
        }
        let during = !stop.load(std::sync::atomic::Ordering::Relaxed);
        churn.join().unwrap();
        println!("K1: 3,000 HROs, churn still running at the end of them: {during}");
        failures
    });
    println!(
        "K1: churn operations {}; failures {}",
        ops.into_inner(),
        failures.len()
    );
    assert!(failures.is_empty(), "K1: {failures:?}");
    drop(h);
    crate::store::retire_test_dir(&base);
}

/// K2: V-E. 1,200 entries of 40-character names; after each buffer 50 names are created, 50 deleted and 50 renamed (net
/// zero); 200 repetitions, each reaching ERROR_NO_MORE_FILES within B_SCAN and returning the stable leaf.
#[test]
#[ignore = "A1 calibration K2: run explicitly"]
fn a1_k2_enumeration_returns_a_stable_leaf_under_churn() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo, GetFileInformationByHandleEx,
    };
    let base = temp_fixture("a1-k2");
    std::fs::create_dir_all(&base).unwrap();
    let name = |i: usize| format!("k2-entry-{i:07}-padding-to-forty-ch.toy");
    assert_eq!(name(0).len(), 40);
    for i in 0..1_199 {
        std::fs::write(base.join(name(i)), "").unwrap();
    }
    let stable = "k2-stable-leaf-padding-to-forty-char.toy";
    std::fs::write(base.join(stable), "").unwrap();
    let h = dir(&base);
    let mut fresh = 1_000_000usize;
    let mut min_buffers = usize::MAX;
    for repetition in 0..200 {
        let mut words = vec![0u64; BUFFER_WORDS];
        let (mut restart, mut buffers, mut entries, mut seen) = (true, 0usize, 0usize, false);
        loop {
            let class = if restart {
                FileIdBothDirectoryRestartInfo
            } else {
                FileIdBothDirectoryInfo
            };
            restart = false;
            // SAFETY: `words` is writable for its length in bytes.
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    h.as_raw_handle(),
                    class,
                    words.as_mut_ptr().cast(),
                    (words.len() * 8) as u32,
                )
            };
            if ok == 0 {
                let error = std::io::Error::last_os_error().raw_os_error().unwrap_or(-1) as u32;
                assert_eq!(error, ERROR_NO_MORE_FILES, "K2 repetition {repetition}");
                break;
            }
            // SAFETY: a u64 array read as bytes.
            let bytes =
                unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), words.len() * 8) };
            entries += parse_entries(bytes, bytes.len(), &mut |long, _| {
                if String::from_utf16_lossy(long) == stable {
                    seen = true;
                }
                Ok(())
            })
            .unwrap_or_else(|r| panic!("K2 repetition {repetition}: {r:?}"));
            buffers += 1;
            assert!(entries <= B_SCAN, "K2 repetition {repetition}: over B_SCAN");
            // Churn on other names: 50 created, 50 deleted, 50 renamed.
            let present: Vec<std::path::PathBuf> = std::fs::read_dir(&base)
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.file_name().unwrap() != stable)
                .take(100)
                .collect();
            for p in &present[..50] {
                std::fs::remove_file(p).unwrap();
            }
            for p in &present[50..100] {
                fresh += 1;
                std::fs::rename(p, base.join(name(fresh))).unwrap();
            }
            for _ in 0..50 {
                fresh += 1;
                std::fs::write(base.join(name(fresh)), "").unwrap();
            }
        }
        min_buffers = min_buffers.min(buffers);
        if repetition == 0 {
            println!("K2: first repetition {buffers} buffers, {entries} entries");
        }
        assert!(
            seen,
            "K2 repetition {repetition}: the stable leaf was not returned"
        );
    }
    println!("K2: 200 repetitions, at least {min_buffers} buffers each");
    assert!(min_buffers >= 3, "K2: fewer than three buffers");
    drop(h);
    crate::store::retire_test_dir(&base);
}

/// C1: the physical read counter counts content reads; HROs, directory opens and enumeration add nothing.
#[test]
#[ignore = "A1 calibration C1: run explicitly"]
fn a1_c1_read_counter_counts_content_reads_only() {
    let counters = std::sync::Arc::new(crate::watch::trace::Counters::default());
    crate::watch::trace::install_counters(counters.clone());
    let base = temp_fixture("a1-c1");
    let root_path = base.join("root");
    std::fs::create_dir_all(root_path.join("q1")).unwrap();
    for i in 0..50 {
        std::fs::write(
            root_path.join("q1").join(format!("present-{i:02}.toy")),
            "def a\n",
        )
        .unwrap();
    }
    let root = crate::confine::Root::new(&root_path).unwrap();
    let info = crate::watch::file_id_info(&dir(&root_path)).unwrap();
    let volume = info.VolumeSerialNumber.to_le_bytes();
    let duty = Duty {
        registration: crate::store::native::Registration {
            volume,
            root_id: info.FileId.Identifier,
            generation: 0,
        },
        identity: crate::index::path_identity("q1/gone-longname.toy"),
        path: "q1/gone-longname.toy".into(),
        spellings: vec![],
        id: crate::store::native::NativeId {
            volume,
            file_id: [0x5a; 16],
        },
        parent_id: file_id(&root_path.join("q1")),
    };
    let mut budget = ScanBudget {
        entries: B_SCAN,
        payload: crate::watch::budget::Payload::default(),
    };
    let reads = || counters.reads.lock().unwrap().len();
    let observed = observe(&root, &duty, &mut budget, &mut || false);
    println!("C1: observation {observed:?}, reads after it {}", reads());
    assert_eq!(observed, Observation::Absent);
    assert_eq!(reads(), 0, "C1: an observation counted a content read");
    root.read_up_to("q1/present-00.toy", 1 << 20).unwrap();
    println!("C1: reads after one content read {}", reads());
    assert_eq!(reads(), 1, "C1: one content read");
    crate::store::retire_test_dir(&base);
}
