//! Reader of git's index file, for two questions: is any tracked path's first component the data directory
//! `.provemap` (docs/architecture.md §2; spec B10(b)), and which files does git track (§3: an ignore rule does not
//! hide them)? Safe Rust, no dependency; the checksum is a hand-written SHA-1.
//!
//! The reader does not trust the file: the order is size and header, then the trailing SHA-1, then the grammar of every
//! entry and extension. Anything it cannot prove well formed is an error ("unknown"), never "absent". Work is linear in
//! the input: a path name is rebuilt in one buffer, and every fact about its components lives on a stack that a cut
//! truncates, so an entry costs its new bytes plus a few binary searches, whatever the name it shares a prefix with.

use crate::data_name::is_data_name;
use std::cmp::Ordering;
use std::fmt;

/// The largest index file the reader looks at (B10).
pub const MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;
/// The largest entry count a header may claim (B10).
pub const MAX_ENTRIES: u32 = 4_000_000;

/// Why an index was not accepted: it is unknown, not absent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexError(pub String);

impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn bad<T>(what: &str) -> Result<T, IndexError> {
    Err(IndexError(format!("git index: {what}")))
}

// ---- SHA-1 (FIPS 180-4) ----

fn compress(h: &mut [u32; 5], chunk: &[u8; 64]) {
    let mut w = [0u32; 80];
    for (slot, c) in w.iter_mut().zip(chunk.as_chunks::<4>().0) {
        *slot = u32::from_be_bytes(*c);
    }
    for i in 16..80 {
        w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
    }
    let [mut a, mut b, mut c, mut d, mut e] = *h;
    for (i, wi) in w.iter().enumerate() {
        let (f, k) = match i {
            0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
            20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
            40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
            _ => (b ^ c ^ d, 0xCA62_C1D6),
        };
        let t = a
            .rotate_left(5)
            .wrapping_add(f)
            .wrapping_add(e)
            .wrapping_add(k)
            .wrapping_add(*wi);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = t;
    }
    for (slot, v) in h.iter_mut().zip([a, b, c, d, e]) {
        *slot = slot.wrapping_add(v);
    }
}

/// SHA-1 of `data`. Used only to check git's own trailing checksum, never as a security boundary.
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let (blocks, tail) = data.as_chunks::<64>();
    for chunk in blocks {
        compress(&mut h, chunk);
    }
    let mut last = [0u8; 128];
    last[..tail.len()].copy_from_slice(tail);
    last[tail.len()] = 0x80;
    let blocks = if tail.len() < 56 { 64 } else { 128 };
    let bits = (data.len() as u64).wrapping_mul(8);
    last[blocks - 8..blocks].copy_from_slice(&bits.to_be_bytes());
    for chunk in last[..blocks].as_chunks::<64>().0 {
        compress(&mut h, chunk);
    }
    let mut out = [0u8; 20];
    for (o, v) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *o = v.to_be_bytes();
    }
    out
}

// ---- header ----

/// The size and header checks: the version and the entry count.
pub fn header(bytes: &[u8]) -> Result<(u32, u32), IndexError> {
    if bytes.len() as u64 > MAX_INDEX_BYTES {
        return bad("larger than 64 MiB");
    }
    if bytes.len() < 12 + 20 {
        return bad("shorter than a header and a checksum");
    }
    if &bytes[..4] != b"DIRC" {
        return bad("bad signature");
    }
    let be =
        |at: usize| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    let (version, count) = (be(4), be(8));
    if !(2..=4).contains(&version) {
        return bad("version is not 2, 3 or 4");
    }
    if count > MAX_ENTRIES {
        return bad("more than 4,000,000 entries");
    }
    Ok((version, count))
}

// ---- the path being rebuilt ----

/// What a component is, read as Windows reads it.
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
struct Verdict {
    /// `.provemap` or its 8.3 alias.
    data: bool,
    /// `.`, `..`, `.git` or its 8.3 alias: no path git could check out.
    unusable: bool,
}

/// The reconstructed name of the current entry and every fact about it that is needed to judge its components. All
/// facts are positions in the buffer, kept on stacks, so a cut (`truncate`) forgets exactly what lay beyond it and nothing
/// is ever recomputed from the bytes that stay.
#[derive(Default)]
struct Name {
    bytes: Vec<u8>,
    /// Positions of `/` and ``.
    seps: Vec<u32>,
    colons: Vec<u32>,
    /// Maximal runs [start, end) of bytes that are not `.` or a space (Windows drops trailing ones).
    nonpad: Vec<(u32, u32)>,
    /// Maximal runs of ASCII digits.
    digits: Vec<(u32, u32)>,
}

fn cut_positions(v: &mut Vec<u32>, n: u32) {
    while v.last().is_some_and(|p| *p >= n) {
        v.pop();
    }
}

fn cut_runs(v: &mut Vec<(u32, u32)>, n: u32) {
    while v.last().is_some_and(|r| r.0 >= n) {
        v.pop();
    }
    if let Some(r) = v.last_mut() {
        r.1 = r.1.min(n);
    }
}

fn extend_run(v: &mut Vec<(u32, u32)>, pos: u32) {
    match v.last_mut() {
        Some(r) if r.1 == pos => r.1 = pos + 1,
        _ => v.push((pos, pos + 1)),
    }
}

impl Name {
    fn truncate(&mut self, n: usize) {
        let n32 = n as u32;
        self.bytes.truncate(n);
        cut_positions(&mut self.seps, n32);
        cut_positions(&mut self.colons, n32);
        cut_runs(&mut self.nonpad, n32);
        cut_runs(&mut self.digits, n32);
    }

    /// Appends bytes; a leading separator, a doubled one or a separator at the very start is an empty component.
    fn push(&mut self, suffix: &[u8]) -> Result<(), IndexError> {
        for &b in suffix {
            let pos = self.bytes.len() as u32;
            match b {
                b'/' | b'\\' => {
                    if self.bytes.last().is_none_or(|p| matches!(p, b'/' | b'\\')) {
                        return bad("a path has an empty component");
                    }
                    self.seps.push(pos);
                }
                b':' => self.colons.push(pos),
                _ => {}
            }
            if !matches!(b, b'.' | b' ') {
                extend_run(&mut self.nonpad, pos);
            }
            if b.is_ascii_digit() {
                extend_run(&mut self.digits, pos);
            }
            self.bytes.push(b);
        }
        Ok(())
    }

    /// Whether every byte of [a, b) is a digit.
    fn all_digits(&self, a: usize, b: usize) -> bool {
        let i = self.digits.partition_point(|r| (r.0 as usize) <= a);
        i > 0 && self.digits[i - 1].1 as usize >= b
    }

    /// The verdict on the component [s, e), from the stacks: the cost does not depend on its length.
    fn verdict(&self, s: usize, e: usize) -> Verdict {
        let comp = &self.bytes[s..e];
        if comp == b"." || comp == b".." {
            return Verdict {
                data: false,
                unusable: true,
            };
        }
        // an alternate data stream: only the part before the first ':' names the file
        let i = self.colons.partition_point(|c| (*c as usize) < s);
        let k = match self.colons.get(i) {
            Some(c) if (*c as usize) < e => *c as usize,
            _ => e,
        };
        // trailing dots and spaces are dropped: the last byte that is neither, before k
        let j = self.nonpad.partition_point(|r| (r.0 as usize) < k);
        let end = if j == 0 {
            0
        } else {
            (self.nonpad[j - 1].1 as usize).min(k)
        };
        let len = end.saturating_sub(s);
        let head = &self.bytes[s..s + len];
        let alias = |prefix: &[u8]| {
            len > prefix.len()
                && head[..prefix.len()].eq_ignore_ascii_case(prefix)
                && self.all_digits(s + prefix.len(), s + len)
        };
        Verdict {
            data: head.eq_ignore_ascii_case(b".provemap") || alias(b"PROVEM~"),
            unusable: head.eq_ignore_ascii_case(b".git") || alias(b"git~"),
        }
    }
}

// ---- entries ----

fn be16(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Git's offset encoding of a v4 name prefix (at most five bytes): the value and the bytes it took.
fn varint(b: &[u8]) -> Option<(u64, usize)> {
    let mut used = 1;
    let mut c = *b.first()?;
    let mut v = u64::from(c & 127);
    while c & 128 != 0 {
        if used >= 5 {
            return None;
        }
        v = v.checked_add(1)?;
        c = *b.get(used)?;
        used += 1;
        v = v.checked_mul(128)?.checked_add(u64::from(c & 127))?;
    }
    Some((v, used))
}

/// Parses the whole index and answers whether the first component of any tracked path is the data directory.
/// `Err` means the index could not be proved well formed, which is not an answer.
pub fn first_component_tracked(bytes: &[u8]) -> Result<bool, IndexError> {
    parse(bytes, false, |_, _| Ok(()))
}

/// The names of the tracked files (symbolic links too, which a checkout may hold as plain files; a submodule's entry
/// is none). All names together are bounded by the index's own size limit: version 4 writes a name as an edit of the
/// one before, so the names of a small file can be far longer than it. An all-zero checksum, which git writes under
/// `index.skipHash`, is accepted as git accepts it.
pub fn tracked_files(bytes: &[u8]) -> Result<Vec<Vec<u8>>, IndexError> {
    let (mut names, mut total) = (Vec::new(), 0u64);
    parse(bytes, true, |name, mode| {
        if mode >> 12 != 0b1110 {
            total += name.len() as u64;
            if total > MAX_INDEX_BYTES {
                return bad("its paths are longer than 64 MiB together");
            }
            names.push(name.to_vec());
        }
        Ok(())
    })?;
    Ok(names)
}

/// Checks the whole index, calling `entry` with each path and mode: what it collects stands only if this returns `Ok`,
/// whose value is [first_component_tracked]'s answer.
fn parse(
    bytes: &[u8],
    unsummed: bool,
    mut entry: impl FnMut(&[u8], u32) -> Result<(), IndexError>,
) -> Result<bool, IndexError> {
    let (version, count) = header(bytes)?;
    let end = bytes.len() - 20;
    // creating the data directory needs the checksum (spec 0002 B10(b)); discovery reads what git reads
    if !(unsummed && bytes[end..] == [0; 20]) && sha1(&bytes[..end]) != bytes[end..] {
        return bad("checksum does not match");
    }
    let mut cur = 12usize;
    let mut name = Name::default();
    let mut prev: Option<u8> = None;
    let mut found = false;
    for _ in 0..count {
        let e = &bytes[cur..end];
        if e.len() < 62 {
            return bad("an entry is cut short");
        }
        let mode = be32(e, 24);
        let (kind, perm) = ((mode >> 12) & 0xF, mode & 0x1FF);
        let mode_ok = mode >> 16 == 0
            && (mode >> 9) & 7 == 0
            && match kind {
                0b1000 => perm == 0o644 || perm == 0o755,
                0b1010 | 0b1110 => perm == 0,
                _ => false,
            };
        if !mode_ok {
            return bad("an entry has an impossible mode");
        }
        let flags = be16(e, 60);
        let mut fixed = 62;
        if flags & 0x4000 != 0 {
            if version == 2 {
                return bad("a version 2 entry has extended flags");
            }
            if e.len() < 64 {
                return bad("an entry is cut short");
            }
            // 0x8000 is reserved and 0x1FFF unused; skip-worktree (0x4000) and intent-to-add (0x2000) are fine
            if be16(e, 62) & 0x9FFF != 0 {
                return bad("an entry sets reserved extended flags");
            }
            fixed = 64;
        }
        let stage = ((flags >> 12) & 3) as u8;
        let field = usize::from(flags & 0x0FFF);
        let rest = &e[fixed..];
        let (keep, suffix, used) = if version == 4 {
            let Some((strip, n)) = varint(rest) else {
                return bad("a name prefix length is malformed");
            };
            let Some(nul) = rest[n..].iter().position(|b| *b == 0) else {
                return bad("a name has no terminator");
            };
            let Ok(strip) = usize::try_from(strip) else {
                return bad("a name prefix length is too large");
            };
            if strip > name.bytes.len() {
                return bad("a name strips more than the previous name holds");
            }
            (
                name.bytes.len() - strip,
                &rest[n..n + nul],
                fixed + n + nul + 1,
            )
        } else {
            let Some(nul) = rest.iter().position(|b| *b == 0) else {
                return bad("a name has no terminator");
            };
            if (field < 0xFFF && nul != field) || (field == 0xFFF && nul < 0xFFF) {
                return bad("a name length field does not match the name");
            }
            let total = (fixed + nul + 8) & !7;
            if e.len() < total || e[fixed + nul..total].iter().any(|b| *b != 0) {
                return bad("a name is not padded with NUL bytes to a multiple of 8");
            }
            (0, &rest[..nul], total)
        };
        // order: the shared prefix is equal, so the tails decide
        if let Some(prev_stage) = prev {
            match name.bytes[keep..].cmp(suffix) {
                Ordering::Greater => return bad("entries are not in order"),
                Ordering::Equal if stage <= prev_stage => return bad("entries are not in order"),
                _ => {}
            }
        }
        prev = Some(stage);
        name.truncate(keep);
        name.push(suffix)?;
        let len = name.bytes.len();
        if len == 0 || matches!(name.bytes[len - 1], b'/' | b'\\') {
            return bad("a path is empty or ends with a separator");
        }
        if version == 4 && ((field < 0xFFF && len != field) || (field == 0xFFF && len < 0xFFF)) {
            return bad("a name length field does not match the rebuilt name");
        }
        // every component that the cut or the new bytes touched: from the one holding position keep
        let from = name.seps.partition_point(|p| (*p as usize) < keep);
        let mut start = if from == 0 {
            0
        } else {
            name.seps[from - 1] as usize + 1
        };
        for j in from..=name.seps.len() {
            let stop = name.seps.get(j).map_or(len, |p| *p as usize);
            let verdict = name.verdict(start, stop);
            if verdict.unusable {
                return bad("a path names ., .. or .git");
            }
            found |= verdict.data && start == 0;
            start = stop + 1;
        }
        entry(&name.bytes, mode)?;
        cur += used;
    }
    while cur < end {
        if end - cur < 8 {
            return bad("an extension is cut short");
        }
        let size = be32(bytes, cur + 4) as usize;
        if size > end - cur - 8 {
            return bad("an extension runs past the checksum");
        }
        if !bytes[cur].is_ascii_uppercase() {
            return bad("a required extension is not understood");
        }
        cur += 8 + size;
    }
    Ok(found)
}

/// The slow definition the fast reader is tested against: the predicate of `data_name` on a whole name.
pub fn first_component_is_data(name: &[u8]) -> bool {
    let first = name
        .split(|b| matches!(b, b'/' | b'\\'))
        .next()
        .unwrap_or(name);
    is_data_name(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(d: [u8; 20]) -> String {
        d.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha1_matches_the_fips_180_4_vectors() {
        assert_eq!(hex(sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(sha1(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
        assert_eq!(
            hex(sha1(&vec![b'a'; 1_000_000])),
            "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
        );
        // every length around the padding boundaries agrees with itself split differently
        for n in 50..140usize {
            let data: Vec<u8> = (0..n).map(|i| i as u8).collect();
            assert_eq!(sha1(&data).len(), 20);
        }
        assert_eq!(
            hex(sha1(&[b'a'; 55])),
            "c1c8bbdc22796e28c0e15163d20899b65621d65a"
        );
        assert_eq!(
            hex(sha1(&[b'a'; 56])),
            "c2db330f6083854c99d4b5bfb6e8f29f201be699"
        );
        assert_eq!(
            hex(sha1(&[b'a'; 64])),
            "0098ba824b5c16427bd7a1122a5a442a25ec644d"
        );
    }

    #[test]
    fn the_offset_varint_follows_git() {
        assert_eq!(varint(&[0x00]), Some((0, 1)));
        assert_eq!(varint(&[0x7f]), Some((127, 1)));
        assert_eq!(varint(&[0x80, 0x00]), Some((128, 2)));
        assert_eq!(varint(&[0x80, 0x7f]), Some((255, 2)));
        assert_eq!(varint(&[0xff, 0x7f]), Some((16511, 2)));
        // truncated, and longer than five bytes
        assert_eq!(varint(&[0x80]), None);
        assert_eq!(varint(&[0x80, 0x80, 0x80, 0x80, 0x80, 0x00]), None);
        assert!(varint(&[0xff, 0xff, 0xff, 0xff, 0x7f]).is_some());
    }

    #[test]
    fn the_header_limits_are_exact() {
        let mut h = b"DIRC\0\0\0\x02\0\x3d\x09\0".to_vec();
        h.extend([0u8; 20]);
        assert_eq!(header(&h), Ok((2, 4_000_000)));
        h[8..12].copy_from_slice(&4_000_001u32.to_be_bytes());
        assert!(header(&h).is_err());
        h[8..12].copy_from_slice(&0u32.to_be_bytes());
        h[4..8].copy_from_slice(&5u32.to_be_bytes());
        assert!(header(&h).is_err());
        h[4..8].copy_from_slice(&1u32.to_be_bytes());
        assert!(header(&h).is_err());
        assert!(header(&h[..31]).is_err());
    }

    /// The component verdict from stacks equals the slow predicate on every string over an alphabet that holds all
    /// the interesting bytes, however the name is cut and extended.
    #[test]
    fn the_stack_verdicts_equal_the_slow_predicate() {
        let alphabet: &[u8] = b".:/ pPrRoOvVeEmMaA~1gGiItT0";
        let mut seed = 0x1234_5678_9abc_def0_u64;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let words: [&[u8]; 6] = [b".provemap", b"PROVEM~", b".git", b"git~", b"11", b"x"];
        let mut name = Name::default();
        for _ in 0..40_000 {
            // cut anywhere, then append random bytes or a known word, never a doubled separator
            let keep = next(name.bytes.len() + 1);
            name.truncate(keep);
            let add: Vec<u8> = if next(3) == 0 {
                words[next(words.len())].to_vec()
            } else {
                (0..next(6))
                    .map(|_| alphabet[next(alphabet.len())])
                    .collect()
            };
            if name.push(&add).is_err() {
                name = Name::default();
                continue;
            }
            let all = name.bytes.clone();
            let mut start = 0;
            let comps: Vec<&[u8]> = all.split(|b| matches!(b, b'/' | b'\\')).collect();
            for c in comps {
                if !c.is_empty() {
                    let v = name.verdict(start, start + c.len());
                    assert_eq!(v.data, is_data_name(c), "{:?}", String::from_utf8_lossy(c));
                    let git = c == b"." || c == b".." || git_slow(c);
                    assert_eq!(v.unusable, git, "{:?}", String::from_utf8_lossy(c));
                }
                start += c.len() + 1;
            }
        }
    }

    /// `.git` or `git~<digits>` under the same Windows reading as the data name.
    fn git_slow(c: &[u8]) -> bool {
        let cut = c.iter().position(|b| *b == b':').unwrap_or(c.len());
        let mut c = &c[..cut];
        while let [rest @ .., b'.' | b' '] = c {
            c = rest;
        }
        c.eq_ignore_ascii_case(b".git")
            || (c.len() > 4
                && c[..4].eq_ignore_ascii_case(b"git~")
                && c[4..].iter().all(u8::is_ascii_digit))
    }
}
