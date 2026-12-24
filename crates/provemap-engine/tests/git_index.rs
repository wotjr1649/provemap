//! The git index reader (docs/architecture.md §2, §3; spec B10(b); design C5-C11, C20, C22): checksum, grammar, limits,
//! real indexes written by git, and linear work on adversarial names.

mod git_support;

use git_support::*;
use provemap_engine::git_index::{
    MAX_INDEX_BYTES, first_component_is_data, first_component_tracked, header, sha1, tracked_files,
};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::Instant;

// ---- a counting allocator: bytes live on this thread, and the highest value they reached ----

struct Counting;

thread_local! {
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            LIVE.with(|v| {
                v.set(v.get() + l.size());
                PEAK.with(|k| k.set(k.get().max(v.get())));
            });
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        LIVE.with(|v| v.set(v.get().saturating_sub(l.size())));
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, new) };
        if !q.is_null() {
            LIVE.with(|v| {
                v.set(v.get().saturating_sub(l.size()) + new);
                PEAK.with(|k| k.set(k.get().max(v.get())));
            });
        }
        q
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// The most bytes this thread held beyond what it held at the start, while running f.
fn peak_of<R>(f: impl FnOnce() -> R) -> (R, usize) {
    let base = LIVE.with(Cell::get);
    PEAK.with(|k| k.set(base));
    let r = f();
    (r, PEAK.with(Cell::get) - base)
}

fn ok(bytes: &[u8]) -> bool {
    first_component_tracked(bytes).unwrap_or_else(|e| panic!("expected a valid index: {e}"))
}

#[track_caller]
fn unknown(bytes: &[u8], what: &str) {
    assert!(first_component_tracked(bytes).is_err(), "{what}: accepted");
}

// ---- C20: SHA-1 against git itself ----

#[test]
fn c20_sha1_equals_the_checksum_git_wrote() {
    let dir = temp("c20");
    repo(&dir, &[("a.txt", "a"), ("sub/b.txt", "b")]);
    let bytes = std::fs::read(dir.join(".git/index")).unwrap();
    assert_eq!(sha1(&bytes[..bytes.len() - 20]), bytes[bytes.len() - 20..]);
}

// ---- C5: real indexes of every version ----

#[test]
fn c5_real_v2_v3_and_v4_indexes_are_parsed_and_a_tracked_entry_is_found() {
    for (label, version) in [("v2", 2), ("v3", 3), ("v4", 4)] {
        let dir = temp(&format!("c5_{label}"));
        repo(
            &dir,
            &[("a.txt", "a"), ("src/b.txt", "b"), ("src/deep/c.txt", "c")],
        );
        if version == 3 {
            // intent-to-add entries need the extended flags of version 3
            std::fs::write(dir.join("new.txt"), "n").unwrap();
            git(&dir, &["add", "-N", "new.txt"]);
        }
        if version == 4 {
            git(&dir, &["update-index", "--index-version", "4"]);
        }
        let bytes = std::fs::read(dir.join(".git/index")).unwrap();
        assert_eq!(
            u32::from_be_bytes(bytes[4..8].try_into().unwrap()),
            version,
            "{label}"
        );
        assert!(!ok(&bytes), "{label}: nothing under .provemap is tracked");
        // a tracked first component, whichever spelling: git records the bytes it is given
        // (git itself refuses spellings with a trailing dot or space on Windows; those are covered by synthetic indexes)
        for name in [".provemap/x", ".PROVEMAP/x", "PROVEM~1/x", ".Provemap/a/b"] {
            git(
                &dir,
                &[
                    "update-index",
                    "--add",
                    "--info-only",
                    "--cacheinfo",
                    &format!(
                        "100644,{},{name}",
                        "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
                    ),
                ],
            );
            let bytes = std::fs::read(dir.join(".git/index")).unwrap();
            assert!(ok(&bytes), "{label}: {name}");
            git(&dir, &["update-index", "--force-remove", name]);
            assert!(
                !ok(&std::fs::read(dir.join(".git/index")).unwrap()),
                "{label}: {name} removed"
            );
        }
    }
}

/// The list discovery asks for is `git ls-files` without submodule entries, and a small version 4 index cannot make it
/// hold names far past its own size.
#[test]
fn tracked_files_are_what_git_lists_and_their_names_are_bounded() {
    let dir = temp("tracked_files");
    repo(&dir, &[("a.txt", "a"), ("src/b.txt", "b")]);
    let cached = "160000,e69de29bb2d1d6434b8b29ae775ad8c2e48c5391,sub";
    git(&dir, &["update-index", "--add", "--cacheinfo", cached]);
    for version in ["2", "4"] {
        git(&dir, &["update-index", "--index-version", version]);
        let bytes = std::fs::read(dir.join(".git/index")).unwrap();
        assert_eq!(
            tracked_files(&bytes).unwrap(),
            [&b"a.txt"[..], b"src/b.txt"],
            "version {version}"
        );
    }
    let edits: Vec<(usize, Vec<u8>)> = (10..80).map(|i| (2, format!("{i}").into_bytes())).collect();
    let mut first = vec![b'a'; 1 << 20];
    first.extend(b"09");
    let sealed = v4_edits(&first, &edits);
    assert!(first_component_tracked(&sealed).is_ok());
    assert!(tracked_files(&sealed).is_err());
}

// ---- C6: limits ----

/// A valid index of exactly this many bytes: one entry and one optional extension that takes up the rest.
fn sized(total: usize) -> Vec<u8> {
    let plain = body(2, &[E::new("a")], &[]);
    let pad = total - plain.len() - 20 - 8;
    seal(body(2, &[E::new("a")], &[(b"ZZZZ", vec![7; pad])]))
}

#[test]
fn c6_the_size_and_entry_count_limits_are_exact() {
    let max = MAX_INDEX_BYTES as usize;
    let at = sized(max);
    assert_eq!(at.len(), max);
    assert!(!ok(&at), "exactly 64 MiB is accepted");
    let over = sized(max + 1);
    assert_eq!(over.len(), max + 1);
    unknown(&over, "64 MiB + 1");
    // the header count: 4,000,000 passes the header check, 4,000,001 does not (a file of that many entries cannot fit
    // in 64 MiB, so the count is exercised on the header alone)
    let mut h = b"DIRC\0\0\0\x02".to_vec();
    h.extend(4_000_000u32.to_be_bytes());
    h.extend([0u8; 20]);
    assert_eq!(header(&h).unwrap(), (2, 4_000_000));
    h[8..12].copy_from_slice(&4_000_001u32.to_be_bytes());
    assert!(header(&h).is_err());
    // a claim of 4,000,000 entries that the file cannot hold is refused by the grammar, not by running past the end
    let mut claim = body(2, &[E::new("a")], &[]);
    claim[8..12].copy_from_slice(&4_000_000u32.to_be_bytes());
    unknown(&seal(claim), "count larger than the entries present");
}

// ---- C7: one fixture per grammar rule ----

fn first(version: u32, mutate: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut b = body(version, &[E::new("a"), E::new("b")], &[]);
    mutate(&mut b);
    seal(b)
}

#[test]
fn c7_every_grammar_rule_refuses_its_violation() {
    assert!(!ok(&first(2, |_| {})) && !ok(&first(3, |_| {})) && !ok(&first(4, |_| {})));
    // extended flags: reserved and unused bits, and the extended bit in version 2
    for bit in [0x8000u16, 0x0001, 0x0100, 0x1000] {
        let b = seal(body(3, &[E::new("a").ext(bit)], &[]));
        unknown(&b, &format!("extended flags {bit:#x}"));
    }
    for good in [0x4000u16, 0x2000, 0x6000] {
        assert!(
            !ok(&seal(body(3, &[E::new("a").ext(good)], &[]))),
            "{good:#x}"
        );
    }
    unknown(
        &seal(body(2, &[E::new("a").ext(0)], &[])),
        "extended bit in v2",
    );
    // modes
    for (label, mode) in [
        ("high bits", REGULAR | 1 << 16),
        ("type 0", 0o000644),
        ("type 1001", 0o110644),
        ("bits 9-11", REGULAR | 0o1000),
        ("perm 600", 0o100600),
        ("perm 664", 0o100664),
        ("symlink with perm", SYMLINK | 0o644),
        ("gitlink with perm", GITLINK | 0o755),
    ] {
        let b = seal(body(2, &[E::new("a").mode(mode)], &[]));
        unknown(&b, label);
    }
    for good in [REGULAR, 0o100755, SYMLINK, GITLINK] {
        assert!(
            !ok(&seal(body(2, &[E::new("a").mode(good)], &[]))),
            "{good:o}"
        );
    }
    // name length field against the actual name, in all three versions that carry it
    for v in [2, 3, 4] {
        unknown(
            &seal(body(v, &[E::new("abc").len_field(2)], &[])),
            "field short",
        );
        unknown(
            &seal(body(v, &[E::new("abc").len_field(4)], &[])),
            "field long",
        );
        unknown(
            &seal(body(v, &[E::new("abc").len_field(0xFFF)], &[])),
            "field 0xFFF, short name",
        );
        unknown(
            &seal(body(v, &[E::new("abc").len_field(0)], &[])),
            "field 0, name present",
        );
    }
    // padding: a non-NUL pad byte, and an entry one pad byte short (the next entry then starts misaligned)
    let mut b = body(2, &[E::new("abc"), E::new("abd")], &[]);
    b[FIRST + 62 + 5] = 1; // name "abc" ends at +65; pad bytes follow
    unknown(&seal(b), "non-NUL padding");
    let mut b = body(2, &[E::new("abc"), E::new("abd")], &[]);
    b.remove(FIRST + 62 + 6);
    unknown(&seal(b), "padding one byte short");
    // a name with no terminator
    let mut b = body(2, &[E::new("abc")], &[]);
    let n = b.len();
    b[n - 5..].fill(b'x');
    unknown(&seal(b), "no terminator");
    // path legality, in every version
    for v in [2, 3, 4] {
        for bad in [
            "",
            "/x",
            "x/",
            "a//b",
            "a\\\\b",
            "\\x",
            "x\\",
            ".",
            "..",
            "a/./b",
            "a/../b",
            "./a",
            "a/..",
            ".git",
            ".GIT",
            ".git/x",
            "a/.git/b",
            "a/.GiT",
            ".git.",
            ".git ",
            ".git. .",
            ".git:x",
            ".git::$INDEX_ALLOCATION/x",
            "git~1",
            "GIT~12/x",
            "a/git~1",
            "git~1.",
            "a\\.git\\b",
            ".git\\x",
        ] {
            let b = seal(body(v, &[E::new(bad)], &[]));
            unknown(&b, &format!("v{v} path {bad:?}"));
        }
        for good in [
            "git~",
            "git~a",
            ".gitx",
            "x.git",
            ".gitignore",
            "a/.github/b",
            "a\\b",
            "..a",
            "a..",
            "git",
            "GIT~1x",
        ] {
            assert!(
                !ok(&seal(body(v, &[E::new(good)], &[]))),
                "v{v} path {good:?}"
            );
        }
    }
    // order: lower name, equal name and stage, lower stage
    for v in [2, 3, 4] {
        unknown(
            &seal(body(v, &[E::new("b"), E::new("a")], &[])),
            "descending",
        );
        unknown(
            &seal(body(v, &[E::new("a"), E::new("a")], &[])),
            "equal name and stage",
        );
        unknown(
            &seal(body(v, &[E::new("a").stage(2), E::new("a").stage(1)], &[])),
            "stage falls",
        );
        unknown(
            &seal(body(v, &[E::new("a/b"), E::new("a")], &[])),
            "a prefix after its extension",
        );
        unknown(
            &seal(body(v, &[E::new("a0"), E::new("a/b")], &[])),
            "'/' sorts before '0'",
        );
        assert!(!ok(&seal(body(v, &[E::new("a"), E::new("a/b")], &[]))));
    }
    // version 4 prefix lengths
    let v4 = |strip: &[u8], first_strip: &[u8]| {
        let mut b = body(4, &[E::new("ab")], &[]);
        // rewrite: first entry's varint, then a hand-made second entry
        b.splice(FIRST + 62..FIRST + 63, first_strip.iter().copied());
        let mut e = E::new("ac");
        e.len_field = Some(2);
        let mut second = Vec::new();
        encode(4, b"ab", &e, &mut second);
        let at = second.len() - 3; // the varint, the suffix "c", the NUL
        second.splice(at..at + 1, strip.iter().copied());
        b.extend(second);
        b[8..12].copy_from_slice(&2u32.to_be_bytes());
        seal(b)
    };
    assert!(!ok(&v4(&[1], &[0])), "control: strip 1 of 'ab'");
    unknown(&v4(&[3], &[0]), "strip more than the previous name");
    unknown(&v4(&[1], &[1]), "the first entry strips");
    unknown(
        &v4(&[0x80, 0x80, 0x80, 0x80, 0x80, 0], &[0]),
        "a six-byte varint",
    );
    unknown(&v4(&[0xff, 0xff, 0xff, 0xff, 0x7f], &[0]), "a huge varint");
    unknown(&v4(&[0x80], &[0]), "a varint cut by the name");
    // extensions and entry counts
    let ext = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut b = body(2, &[E::new("a")], &[(b"TREE", vec![0; 4])]);
        f(&mut b);
        seal(b)
    };
    assert!(!ok(&ext(&|_| {})), "control");
    unknown(
        &ext(&|b| b[FIRST + 64 + 4..FIRST + 64 + 8].copy_from_slice(&100u32.to_be_bytes())),
        "size past the checksum",
    );
    unknown(&ext(&|b| b.extend(*b"TRE")), "fewer than 8 bytes left");
    unknown(
        &ext(&|b| {
            let n = b.len();
            b[n - 12] = b'l';
        }),
        "lowercase signature",
    );
    unknown(
        &ext(&|b| {
            let n = b.len();
            b[n - 12] = 0;
        }),
        "NUL signature",
    );
    unknown(
        &ext(&|b| {
            let n = b.len();
            b[n - 12] = b'[';
        }),
        "signature just above Z",
    );
    unknown(
        &ext(&|b| {
            let n = b.len();
            b[n - 12] = b'@';
        }),
        "signature just below A",
    );
    unknown(
        &ext(&|b| b[8..12].copy_from_slice(&2u32.to_be_bytes())),
        "count above the entries",
    );
    unknown(
        &ext(&|b| b[8..12].copy_from_slice(&0u32.to_be_bytes())),
        "count below the entries",
    );
}

// ---- C8: valid shapes ----

fn long_name(n: usize) -> String {
    let mut s = String::new();
    while s.len() < n {
        s.push_str("segment_");
        s.push_str(&(s.len() % 9973).to_string());
        s.push('/');
    }
    s.truncate(n);
    s.trim_end_matches('/').to_string() + "x"
}

#[test]
fn c8_valid_shapes_are_accepted() {
    for v in [2, 3, 4] {
        let nm = |s: &str| E::new(s);
        assert!(
            !ok(&seal(body(
                v,
                &[
                    nm("a").stage(1),
                    nm("a").stage(2),
                    nm("a").stage(3),
                    nm("b")
                ],
                &[]
            ))),
            "stages v{v}"
        );
        let mut av = nm("a");
        av.assume_valid = true;
        assert!(
            !ok(&seal(body(v, &[av, nm("b")], &[]))),
            "assume-valid v{v}"
        );
        let names = [
            "a/b",
            "a/b.c",
            "a/b/c",
            "a0",
            "provemap",
            ".provemapx",
            "x/.provemap",
            "x/PROVEM~1",
            ".provem",
            "ü/ñ",
        ];
        let mut sorted: Vec<&str> = names.to_vec();
        sorted.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
        let es: Vec<E> = sorted.iter().map(|n| nm(n)).collect();
        assert!(!ok(&seal(body(v, &es, &[]))), "names v{v}");
        let name = long_name(5000);
        assert!(
            !ok(&seal(body(v, &[nm(&name)], &[]))),
            "5000-byte name v{v}"
        );
        assert!(
            !ok(&seal(body(v, &[nm("a")], &[(b"ZZZZ", vec![1, 2, 3])]))),
            "optional extension v{v}"
        );
    }
    for v in [3, 4] {
        let e = |x| E::new("a").ext(x);
        assert!(!ok(&seal(body(v, &[e(0x4000)], &[]))), "skip-worktree v{v}");
        assert!(!ok(&seal(body(v, &[e(0x2000)], &[]))), "intent-to-add v{v}");
    }
    // version 4: very long names and deep shared prefixes
    assert!(
        !ok(&seal(body(4, &[E::new(long_name(100 * 1024))], &[]))),
        "100 KiB"
    );
    assert!(
        !ok(&seal(body(4, &[E::new(long_name(8 * 1024 * 1024))], &[]))),
        "8 MiB"
    );
    let deep: Vec<String> = (0..2000)
        .map(|i| format!("d/d/d/d/d/d/d/d/d/d/d/d/f{i:05}"))
        .collect();
    let es: Vec<E> = deep.iter().map(E::new).collect();
    assert!(!ok(&seal(body(4, &es, &[]))), "deep shared prefix");
    // a tracked spelling anywhere in the list is found, in every version
    for v in [2, 3, 4] {
        let es = [E::new(".PROVEMAP./x"), E::new("a")];
        let mut es = es.to_vec();
        es.sort_by(|a, b| a.name.cmp(&b.name));
        assert!(ok(&seal(body(v, &es, &[]))), "v{v}");
    }
}

/// Review 146 F13: the facts about a component survive a cut only for the bytes that stay. Two pairs of entries whose
/// second entry cuts into the first one's first component, with and without a long run of digits shared by both.
#[test]
fn c8_f13_a_cut_forgets_exactly_the_facts_beyond_it() {
    for digits in [0usize, 1024 * 1024] {
        let q = format!("PROVEM~{}{}", "1".repeat(9), "1".repeat(digits));
        let case = |first: String, keep: usize, tail: &str| -> bool {
            let second = format!("{}{tail}", &first[..keep]);
            let es = [E::new(&first), E::new(&second)];
            assert!(first.as_bytes() < second.as_bytes());
            ok(&seal(body(4, &es, &[])))
        };
        // the non-digit stays with the cut: "<q>1!2" is not a data name
        let a = format!("{q}1!1/x");
        assert!(!case(a.clone(), q.len() + 2, "2/y"), "A, {digits} digits");
        // the non-digit is cut away: "<q>112" is a data name, and a stale "first non-digit" would hide it
        let b = format!("{q}11!/x");
        assert!(case(b, q.len() + 2, "2/y"), "B, {digits} digits");
        // the digits run on past the cut and the new byte is not a digit: "<q>11a2" is not a data name, and a stale
        // digit run that still reaches past the cut would call it one
        let c = format!("{q}1111!/x");
        assert!(!case(c, q.len() + 2, "a2/y"), "C, {digits} digits");
    }
}

/// A colon past the cut is forgotten with it: ".prove:map/x" is not a data name (cut at the colon), and ".provemap/y"
/// that keeps its first six bytes is.
#[test]
fn c8_f13_a_colon_past_the_cut_is_forgotten() {
    let es = [E::new(".prove:map/x"), E::new(".provemap/y")];
    assert!(ok(&seal(body(4, &es, &[]))));
}

// ---- C9: integrity before grammar ----

#[test]
fn c9_the_checksum_is_checked_before_the_grammar() {
    let good = seal(body(
        2,
        &[E::new("a"), E::new("b")],
        &[(b"TREE", vec![0; 6])],
    ));
    assert!(!ok(&good));
    for cut in [
        0,
        5,
        11,
        12,
        31,
        32,
        12 + 30,
        good.len() / 2,
        good.len() - 21,
        good.len() - 20,
        good.len() - 1,
    ] {
        unknown(&good[..cut], &format!("cut at {cut}"));
    }
    let mut bad = good.clone();
    bad[0] = b'X';
    unknown(&bad, "magic");
    for at in [
        4,
        8,
        12,
        30,
        good.len() / 2,
        good.len() - 21,
        good.len() - 1,
    ] {
        let mut bad = good.clone();
        bad[at] ^= 1;
        unknown(&bad, &format!("flipped byte {at}"));
    }
    for v in [0u32, 1, 5, 0x0200_0000] {
        let mut b = body(2, &[E::new("a")], &[]);
        b[4..8].copy_from_slice(&v.to_be_bytes());
        unknown(&seal(b), &format!("version {v}"));
    }
    // a valid grammar with a wrong checksum is still unknown: nothing is read from an unproven file
    let mut wrong = good.clone();
    let n = wrong.len();
    wrong[n - 1] ^= 0xff;
    unknown(&wrong, "wrong trailer");
}

// ---- C10: mutated indexes never panic and never disagree with a slow reading ----

/// A plain reading of the entry names, with no legality rules (they are the fast reader's business): None when the
/// bytes are not an index of that layout at all.
fn slow_names(bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
    let version = u32::from_be_bytes(bytes.get(4..8)?.try_into().ok()?);
    let count = u32::from_be_bytes(bytes.get(8..12)?.try_into().ok()?) as usize;
    let end = bytes.len().checked_sub(20)?;
    let mut at = 12;
    let mut names: Vec<Vec<u8>> = Vec::new();
    for _ in 0..count {
        let flags = u16::from_be_bytes(bytes.get(at + 60..at + 62)?.try_into().ok()?);
        let mut fixed = 62;
        if flags & 0x4000 != 0 {
            fixed += 2;
        }
        let mut p = at + fixed;
        let name = if version == 4 {
            let mut strip = 0usize;
            let mut c = *bytes.get(p)?;
            p += 1;
            strip += usize::from(c & 127);
            while c & 128 != 0 {
                strip += 1;
                c = *bytes.get(p)?;
                p += 1;
                strip = (strip << 7) + usize::from(c & 127);
            }
            let prev = names.last().cloned().unwrap_or_default();
            let mut n = prev[..prev.len().checked_sub(strip)?].to_vec();
            let nul = bytes[p..end].iter().position(|b| *b == 0)?;
            n.extend(&bytes[p..p + nul]);
            at = p + nul + 1;
            n
        } else {
            let nul = bytes[p..end].iter().position(|b| *b == 0)?;
            let n = bytes[p..p + nul].to_vec();
            at += (fixed + nul + 8) & !7;
            n
        };
        if at > end {
            return None;
        }
        names.push(name);
    }
    Some(names)
}

#[test]
fn c10_mutated_indexes_never_panic_and_every_answer_equals_the_slow_reading() {
    let dir = temp("c10");
    repo(
        &dir,
        &[
            ("a.txt", "a"),
            ("src/b.txt", "b"),
            ("src/deep/c.txt", "c"),
            ("z/.PROVEMAP/y", "y"),
        ],
    );
    let v2 = std::fs::read(dir.join(".git/index")).unwrap();
    git(&dir, &["update-index", "--index-version", "4"]);
    let v4 = std::fs::read(dir.join(".git/index")).unwrap();
    let names: Vec<String> = (0..60)
        .map(|i| format!("dir{}/file{i:03}", i / 7))
        .collect();
    let es: Vec<E> = names.iter().map(E::new).collect();
    let synth = [
        body(2, &es, &[(b"TREE", vec![1; 9])]),
        body(3, &es, &[]),
        body(4, &es, &[]),
    ];
    let mut seeds: Vec<Vec<u8>> = vec![v2[..v2.len() - 20].to_vec(), v4[..v4.len() - 20].to_vec()];
    seeds.extend(synth);
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let started = Instant::now();
    let (mut accepted, mut refused) = (0, 0);
    for round in 0..3000 {
        let mut b = seeds[round % seeds.len()].clone();
        match next(4) {
            0 => {
                let at = next(b.len());
                b[at] = next(256) as u8;
            }
            1 => {
                for _ in 0..1 + next(4) {
                    let at = next(b.len());
                    b[at] ^= 1 << next(8);
                }
            }
            2 => {
                let at = next(b.len());
                b.truncate(at);
            }
            _ => {
                let at = next(b.len());
                b.insert(at, next(256) as u8);
            }
        }
        // sealed again, so the grammar is reached; a cut or insertion can break the count, which the grammar then refuses
        let sealed = seal(b);
        match first_component_tracked(&sealed) {
            Ok(found) => {
                accepted += 1;
                let slow = slow_names(&sealed).unwrap_or_else(|| {
                    panic!("round {round}: accepted what the slow reading rejects")
                });
                assert_eq!(
                    found,
                    slow.iter().any(|n| first_component_is_data(n)),
                    "round {round}"
                );
            }
            Err(_) => refused += 1,
        }
    }
    assert!(
        accepted > 100 && refused > 100,
        "the mutations must reach both outcomes: {accepted} / {refused}"
    );
    assert!(
        started.elapsed().as_secs() < 30,
        "3,000 mutations took {:?}",
        started.elapsed()
    );
}

// ---- C11: what git itself writes ----

fn signatures(bytes: &[u8]) -> Vec<String> {
    // the optional extensions follow the entries; found by walking them back from the checksum is not possible, so
    // look for each signature the test expects after the entry area
    let mut found = Vec::new();
    for sig in [
        "TREE", "UNTR", "REUC", "EOIE", "IEOT", "FSMN", "link", "sdir",
    ] {
        if bytes.windows(4).any(|w| w == sig.as_bytes()) {
            found.push(sig.to_string());
        }
    }
    found
}

#[test]
fn c11_the_extensions_git_writes_are_skipped_or_refused_as_designed() {
    let dir = temp("c11");
    repo(
        &dir,
        &[("a.txt", "a"), ("src/b.txt", "b"), ("src/c.txt", "c")],
    );
    git(&dir, &["update-index", "--untracked-cache"]);
    git(&dir, &["update-index", "--test-untracked-cache"]);
    // resolve-undo: a conflicting merge resolved with add
    git(&dir, &["checkout", "-q", "-b", "side"]);
    std::fs::write(dir.join("a.txt"), "side").unwrap();
    git(&dir, &["commit", "-q", "-am", "side"]);
    git(&dir, &["checkout", "-q", "main"]);
    std::fs::write(dir.join("a.txt"), "main").unwrap();
    git(&dir, &["commit", "-q", "-am", "main"]);
    assert!(
        !git_raw(&dir, &["merge", "side"]).status.success(),
        "the merge conflicts"
    );
    std::fs::write(dir.join("a.txt"), "resolved").unwrap();
    git(&dir, &["add", "a.txt"]);
    git(&dir, &["write-tree"]);
    let bytes = std::fs::read(dir.join(".git/index")).unwrap();
    let sigs = signatures(&bytes);
    for want in ["TREE", "UNTR", "REUC"] {
        assert!(
            sigs.iter().any(|s| s == want),
            "git wrote {sigs:?}, not {want}"
        );
    }
    assert!(!ok(&bytes), "TREE, UNTR and REUC are optional and skipped");
    // EOIE and IEOT: written with an index of several threads' worth of entries
    let many = temp("c11_many");
    git(&many, &["init", "-q"]);
    for i in 0..300 {
        std::fs::write(many.join(format!("f{i:04}.txt")), "x").unwrap();
    }
    git(&many, &["-c", "index.threads=4", "add", "-A"]);
    git(
        &many,
        &["-c", "index.threads=4", "update-index", "--refresh"],
    );
    let bytes = std::fs::read(many.join(".git/index")).unwrap();
    let sigs = signatures(&bytes);
    for want in ["EOIE", "IEOT"] {
        assert!(
            sigs.iter().any(|s| s == want),
            "git wrote {sigs:?}, not {want}"
        );
    }
    assert!(!ok(&bytes), "EOIE and IEOT are optional and skipped");
    // split index: the 'link' extension is required to make sense of the file
    git(&many, &["update-index", "--split-index"]);
    let bytes = std::fs::read(many.join(".git/index")).unwrap();
    assert!(signatures(&bytes).iter().any(|s| s == "link"));
    unknown(&bytes, "split index");
    // sparse index: the 'sdir' extension
    let sparse = temp("c11_sparse");
    repo(
        &sparse,
        &[("a.txt", "a"), ("d1/x.txt", "x"), ("d2/y.txt", "y")],
    );
    git(
        &sparse,
        &["sparse-checkout", "init", "--cone", "--sparse-index"],
    );
    git(&sparse, &["sparse-checkout", "set", "d1"]);
    let bytes = std::fs::read(sparse.join(".git/index")).unwrap();
    assert!(
        signatures(&bytes).iter().any(|s| s == "sdir"),
        "git wrote {:?}",
        signatures(&bytes)
    );
    unknown(&bytes, "sparse index");
    // a repository of another object format: the checksum is not SHA-1
    let sha256 = temp("c11_sha256");
    git(&sha256, &["init", "-q", "--object-format=sha256"]);
    std::fs::write(sha256.join("a.txt"), "a").unwrap();
    git(&sha256, &["add", "-A"]);
    let bytes = std::fs::read(sha256.join(".git/index")).unwrap();
    unknown(&bytes, "sha256 repository");
    // without a checksum the wrong object format still shows in the entries
    let sha256 = temp("c11_sha256_unsummed");
    git(&sha256, &["init", "-q", "--object-format=sha256"]);
    std::fs::write(sha256.join("a.txt"), "a").unwrap();
    git(&sha256, &["-c", "index.skipHash=true", "add", "-A"]);
    let bytes = std::fs::read(sha256.join(".git/index")).unwrap();
    assert_eq!(bytes[bytes.len() - 20..], [0; 20]);
    assert!(tracked_files(&bytes).is_err(), "sha256 without a checksum");
}

/// git writes no checksum under `index.skipHash`, which `feature.manyFiles` turns on: discovery reads such an index as
/// git does. Creating the data directory still refuses it (spec 0002 B10(b)), and both refuse a wrong checksum.
#[test]
fn an_index_without_a_checksum_is_read_for_tracked_files_only() {
    let dir = temp("skip_hash");
    git(&dir, &["init", "-q"]);
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    git(&dir, &["-c", "feature.manyFiles=true", "add", "-A"]);
    let bytes = std::fs::read(dir.join(".git/index")).unwrap();
    assert_eq!(bytes[bytes.len() - 20..], [0; 20], "git wrote no checksum");
    assert_eq!(tracked_files(&bytes).unwrap(), [b"a.txt".to_vec()]);
    unknown(&bytes, "no checksum, for the data directory");
    let mut wrong = bytes;
    *wrong.last_mut().unwrap() = 1;
    assert!(tracked_files(&wrong).is_err(), "a wrong checksum");
}

// ---- C22: linear work and bounded memory ----

/// Three bytes of a counter that sort in order and are never separators, digits, dots or spaces.
fn counter(i: usize) -> Vec<u8> {
    vec![
        0x80 + (i >> 14) as u8 % 128,
        0x80 + (i >> 7) as u8 % 128,
        0x80 + i as u8 % 128,
    ]
}

#[test]
fn c22_adversarial_names_cost_their_bytes_and_a_complete_index_fits_the_limit() {
    const M: usize = 1024 * 1024;
    // (1) one 1 MiB first component, edited by 20,000 one-entry changes of its last three bytes
    let mut first = vec![b'a'; M - 3];
    first.extend(counter(0));
    let edits: Vec<(usize, Vec<u8>)> = (1..=20_000).map(|i| (3, counter(i))).collect();
    let sealed = v4_edits(&first, &edits);
    assert!(
        sealed.len() < 4 * M,
        "the index is the first name once and small edits"
    );
    let started = Instant::now();
    let (answer, peak) = peak_of(|| first_component_tracked(&sealed));
    assert!(!answer.unwrap());
    assert!(
        started.elapsed().as_secs() < 5,
        "took {:?}",
        started.elapsed()
    );
    assert!(peak < 8 * M, "peak {peak}");
    // (2) the same, but every entry cuts inside the first component and then adds a path below it
    let mut first = vec![b'a'; M - 3];
    first.extend(counter(0));
    first.extend(b"/x");
    let edits: Vec<(usize, Vec<u8>)> = (1..=20_000)
        .map(|i| {
            let mut s = counter(i);
            s.extend(b"/x");
            (5, s)
        })
        .collect();
    let sealed = v4_edits(&first, &edits);
    let started = Instant::now();
    assert!(!ok(&sealed));
    assert!(
        started.elapsed().as_secs() < 5,
        "took {:?}",
        started.elapsed()
    );
    // (3) a first component that is 1 MiB of dots and spaces, with a changing tail of dots and spaces
    let mut first = b". ".repeat(M / 2 - 3);
    first.extend(counter(0));
    first.extend(b". .");
    let edits: Vec<(usize, Vec<u8>)> = (1..=20_000)
        .map(|i| {
            let mut s = counter(i);
            s.extend(b". .");
            (6, s)
        })
        .collect();
    let sealed = v4_edits(&first, &edits);
    let started = Instant::now();
    assert!(!ok(&sealed));
    assert!(
        started.elapsed().as_secs() < 5,
        "took {:?}",
        started.elapsed()
    );
    // (4) a first component of 1 MiB of digits behind PROVEM~, its last five digits counting up: a data name every time
    let mut first = b"PROVEM~".to_vec();
    first.extend(vec![b'1'; M - 5]);
    first.extend(b"00000");
    let edits: Vec<(usize, Vec<u8>)> = (1..=20_000)
        .map(|i| (5, format!("{i:05}").into_bytes()))
        .collect();
    let sealed = v4_edits(&first, &edits);
    let started = Instant::now();
    assert!(ok(&sealed), "a long alias of the data name is tracked");
    assert!(
        started.elapsed().as_secs() < 5,
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn c22_a_complete_index_at_the_size_limit_and_a_header_at_the_entry_limit() {
    // 900,000 entries named 0000000 .. 0899999: 72 bytes each, 64,800,032 bytes with header and checksum
    let es: Vec<E> = (0..900_000).map(|i| E::new(format!("{i:07}"))).collect();
    let sealed = seal(body(2, &es, &[]));
    assert_eq!(sealed.len(), 64_800_032);
    assert!((sealed.len() as u64) < MAX_INDEX_BYTES);
    drop(es);
    let started = Instant::now();
    let (answer, peak) = peak_of(|| first_component_tracked(&sealed));
    assert!(!answer.unwrap());
    assert!(
        started.elapsed().as_secs() < 50,
        "took {:?}",
        started.elapsed()
    );
    // the reader's own memory: the name buffer and a few stacks, nowhere near the input
    assert!(
        peak < 64 * 1024 * 1024,
        "peak {peak} bytes for a {} byte index",
        sealed.len()
    );
    // a 4,000,000-entry file is 248,000,032 bytes at least: beyond 64 MiB, refused on size alone
    const { assert!(4_000_000u64 * 62 + 32 > MAX_INDEX_BYTES) };
    assert!(first_component_tracked(&vec![0u8; MAX_INDEX_BYTES as usize + 1]).is_err());
}
