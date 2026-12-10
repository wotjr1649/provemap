//! Test-only audit of the committed transactions in `graph.db-wal` (stage-4 correction r3, WAL delta §1), from
//! ordinary reads of the WAL and of `graph.db` only: `graph.db-shm` is never read. The baseline is taken under a
//! write-less `BEGIN IMMEDIATE` fence, so it equals the held pin's snapshot whatever read mark the pin took.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::{Connection, TransactionBehavior};

pub const RECOVERY: &str = "watch_recovery_pending";

/// The audited part of one committed state: the `native_debt` rows (identity to file ID and roles) and whether
/// `meta` holds the recovery marker.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub debt: BTreeMap<String, (Vec<u8>, i64)>,
    pub recovery: bool,
}

/// One decoded commit: its state and the WAL bytes its transaction spans.
pub struct Commit {
    pub state: State,
    pub bytes: u64,
}

/// SQLite's own view of the same state, in `conn`'s snapshot.
pub fn view(conn: &Connection) -> rusqlite::Result<State> {
    let mut rows = conn.prepare("SELECT identity, file_id, roles FROM native_debt")?;
    let debt = rows
        .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
        .collect::<rusqlite::Result<_>>()?;
    let recovery: i64 = conn.query_row(
        "SELECT count(*) FROM meta WHERE key = ?1",
        [RECOVERY],
        |r| r.get(0),
    )?;
    Ok(State {
        debt,
        recovery: recovery > 0,
    })
}

/// A WAL header (SQLite file format, "WAL File Format").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    big: bool,
    pub page: usize,
    pub sequence: u32,
    pub salts: [u32; 2],
    sum: [u32; 2],
}

fn be32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
}

/// The header at the start of `bytes`, checked: magic, version, page size and checksum.
pub fn header(bytes: &[u8]) -> Result<Header, String> {
    let bad = |what: String| Err(format!("audit inconclusive: WAL header: {what}"));
    if bytes.len() < 32 {
        return bad(format!("{} bytes", bytes.len()));
    }
    let big = match be32(bytes, 0) {
        0x377f_0682 => false,
        0x377f_0683 => true,
        magic => return bad(format!("magic {magic:#x}")),
    };
    if be32(bytes, 4) != 3_007_000 {
        return bad(format!("version {}", be32(bytes, 4)));
    }
    let page = be32(bytes, 8) as usize;
    if !page.is_power_of_two() || !(512..=65536).contains(&page) {
        return bad(format!("page size {page}"));
    }
    let sum = checksum(big, &bytes[..24], [0, 0]);
    if sum != [be32(bytes, 24), be32(bytes, 28)] {
        return bad("checksum".into());
    }
    Ok(Header {
        big,
        page,
        sequence: be32(bytes, 12),
        salts: [be32(bytes, 16), be32(bytes, 20)],
        sum,
    })
}

/// SQLite's cumulative WAL checksum over `data`, reading words in the byte order the magic selects.
fn checksum(big: bool, data: &[u8], [mut s0, mut s1]: [u32; 2]) -> [u32; 2] {
    let word = |b: &[u8]| {
        let b = b.try_into().unwrap();
        if big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        }
    };
    for pair in data.as_chunks::<8>().0 {
        s0 = s0.wrapping_add(word(&pair[..4])).wrapping_add(s1);
        s1 = s1.wrapping_add(word(&pair[4..])).wrapping_add(s0);
    }
    [s0, s1]
}

/// One complete transaction: its pages in frame order, the database size its commit frame records, the offset just
/// past its commit frame and the cumulative checksum there.
pub struct Txn {
    pages: Vec<(u32, Vec<u8>)>,
    size: u32,
    pub end: u64,
    sum: [u32; 2],
}

/// The complete transactions in `bytes` (the WAL from offset `start` on), walked from the cumulative checksum
/// `sum`, and the number of valid frames. The valid prefix ends at the first frame whose salts or checksum do not
/// verify, or at a partial frame; frames after the last commit frame are an incomplete transaction, never reported.
pub fn transactions(h: &Header, bytes: &[u8], start: u64, mut sum: [u32; 2]) -> (Vec<Txn>, usize) {
    let frame = 24 + h.page;
    let (mut out, mut pages, mut valid) = (Vec::new(), Vec::new(), 0);
    for (k, f) in bytes.chunks_exact(frame).enumerate() {
        if [be32(f, 8), be32(f, 12)] != h.salts {
            break;
        }
        sum = checksum(h.big, &f[24..], checksum(h.big, &f[..8], sum));
        if sum != [be32(f, 16), be32(f, 20)] {
            break;
        }
        valid += 1;
        pages.push((be32(f, 0), f[24..].to_vec()));
        if be32(f, 4) != 0 {
            out.push(Txn {
                pages: std::mem::take(&mut pages),
                size: be32(f, 4),
                end: start + ((k + 1) * frame) as u64,
                sum,
            });
        }
    }
    (out, valid)
}

/// Reads at `offset` until `buf` is full or the file ends; returns the bytes read.
fn read_at(file: &fs::File, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
    let mut done = 0;
    while done < buf.len() {
        match file.seek_read(&mut buf[done..], offset + done as u64)? {
            0 => break,
            n => done += n,
        }
    }
    Ok(done)
}

/// How the fence went: the wait to acquire it and how long it was held.
#[derive(Debug)]
pub struct Fence {
    pub waited: Duration,
    pub held: Duration,
}

/// Delta §1.1: a write-less `BEGIN IMMEDIATE` on `fence` (none only for the fence-boundary demonstration), the pin's
/// `BEGIN` and first `SELECT`, `between` (a calibration step), one raw read of the WAL, then the fence's `ROLLBACK`
/// (also on error, through transaction ownership). Returns the audit, its baseline state and the pin's own view.
pub fn establish(
    fence: Option<&mut Connection>,
    pin: &Connection,
    dir: &Path,
    between: impl FnOnce(),
) -> Result<(Audit, State, State, Fence), String> {
    let t0 = Instant::now();
    let fence = fence
        .map(|c| c.transaction_with_behavior(TransactionBehavior::Immediate))
        .transpose()
        .map_err(|e| format!("audit inconclusive: fence: {e}"))?;
    let waited = t0.elapsed();
    let t1 = Instant::now();
    let pinned = pin
        .execute_batch("BEGIN")
        .and_then(|()| pin.query_row("SELECT count(*) FROM meta", [], |r| r.get::<_, i64>(0)))
        .map_err(|e| format!("audit inconclusive: pin: {e}"));
    let result = pinned.and_then(|_| {
        between();
        Audit::baseline(dir, pin)
    });
    if let Some(fence) = fence {
        fence
            .rollback()
            .map_err(|e| format!("audit inconclusive: fence release: {e}"))?;
    }
    let held = t1.elapsed();
    let (audit, state) = result?;
    let pinned = view(pin).map_err(|e| format!("audit inconclusive: pin view: {e}"))?;
    Ok((audit, state, pinned, Fence { waited, held }))
}

/// The committed states of one audited interval: the overlay of every page written by an applied transaction of the
/// current epoch, over `graph.db` (delta §1.2).
pub struct Audit {
    wal: PathBuf,
    db: fs::File,
    page: usize,
    usable: usize,
    roots: [u32; 2],
    /// "E", "H" or "C" (delta §1.1).
    pub baseline: &'static str,
    epoch: Option<Header>,
    /// Whether the first header after an E baseline was accepted as the initial epoch.
    pub initial: bool,
    end: u64,
    sum: [u32; 2],
    size: u32,
    overlay: HashMap<u32, Vec<u8>>,
    /// Commits decoded after the baseline.
    pub commits: usize,
}

impl Audit {
    fn baseline(dir: &Path, pin: &Connection) -> Result<(Audit, State), String> {
        let sql = |e: rusqlite::Error| format!("audit inconclusive: pin: {e}");
        let pragma = |name: &str| {
            pin.query_row(&format!("PRAGMA {name}"), [], |r| r.get::<_, i64>(0))
                .map_err(sql)
        };
        let encoding: String = pin
            .query_row("PRAGMA encoding", [], |r| r.get(0))
            .map_err(sql)?;
        if pragma("mmap_size")? != 0 || pragma("auto_vacuum")? != 0 || encoding != "UTF-8" {
            return Err(format!(
                "audit inconclusive: mmap_size {}, auto_vacuum {}, encoding {encoding}",
                pragma("mmap_size")?,
                pragma("auto_vacuum")?
            ));
        }
        let page = pragma("page_size")? as usize;
        let root = |name: &str| {
            pin.query_row(
                "SELECT rootpage FROM sqlite_schema WHERE name = ?1",
                [name],
                |r| r.get::<_, u32>(0),
            )
            .map_err(sql)
        };
        let roots = [root("native_debt")?, root("meta")?];
        let wal = dir.join("graph.db-wal");
        let raw = match fs::read(&wal) {
            Ok(raw) => raw,
            Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("audit inconclusive: read the WAL: {e}")),
        };
        let db = fs::File::open(dir.join("graph.db"))
            .map_err(|e| format!("audit inconclusive: open graph.db: {e}"))?;
        let mut audit = Audit {
            wal,
            db,
            page,
            usable: page,
            roots,
            baseline: "E",
            epoch: None,
            initial: false,
            end: 0,
            sum: [0, 0],
            size: pragma("page_count")? as u32,
            overlay: HashMap::new(),
            commits: 0,
        };
        if !raw.is_empty() {
            let h = header(&raw)?;
            if h.page != page {
                return Err(format!(
                    "audit inconclusive: WAL page size {} against {page}",
                    h.page
                ));
            }
            (audit.epoch, audit.end, audit.sum, audit.baseline) = (Some(h), 32, h.sum, "H");
            for txn in transactions(&h, &raw[32..], 32, h.sum).0 {
                audit.apply(txn);
                audit.baseline = "C";
            }
        }
        audit.usable = page - usize::from(audit.page(1)?[20]);
        let state = audit.state()?;
        Ok((audit, state))
    }

    pub fn epoch(&self) -> Option<Header> {
        self.epoch
    }

    /// The offset just past the last applied commit frame (the logical WAL extent).
    pub fn extent(&self) -> u64 {
        self.end
    }

    /// Whether the `native_debt` root is an interior page.
    pub fn interior(&self) -> Result<bool, String> {
        Ok(self.page(self.roots[0])?[0] == 0x02)
    }

    fn apply(&mut self, txn: Txn) {
        self.overlay.extend(txn.pages);
        (self.size, self.end, self.sum) = (txn.size, txn.end, txn.sum);
    }

    fn page(&self, pgno: u32) -> Result<Vec<u8>, String> {
        if pgno == 0 || pgno > self.size {
            return Err(format!(
                "audit inconclusive: page {pgno} outside a database of {} pages",
                self.size
            ));
        }
        if let Some(page) = self.overlay.get(&pgno) {
            return Ok(page.clone());
        }
        let mut page = vec![0; self.page];
        match read_at(&self.db, &mut page, u64::from(pgno - 1) * self.page as u64) {
            Ok(n) if n == self.page => Ok(page),
            Ok(n) => Err(format!(
                "audit inconclusive: graph.db page {pgno} read {n} bytes"
            )),
            Err(e) => Err(format!("audit inconclusive: graph.db page {pgno}: {e}")),
        }
    }

    fn state(&self) -> Result<State, String> {
        let load = |pgno| self.page(pgno);
        let mut debt = BTreeMap::new();
        for row in rows(&load, self.usable, self.roots[0], 9)? {
            match (&row[0], &row[5], &row[8]) {
                (Value::Bytes(identity), Value::Bytes(file), Value::Int(roles)) => {
                    let identity = String::from_utf8(identity.clone())
                        .map_err(|e| format!("audit inconclusive: identity: {e}"))?;
                    debt.insert(identity, (file.clone(), *roles));
                }
                _ => {
                    return Err(format!(
                        "audit inconclusive: a native_debt row of unexpected types: {row:?}"
                    ));
                }
            }
        }
        let recovery = rows(&load, self.usable, self.roots[1], 1)?
            .iter()
            .any(|row| row[0] == Value::Bytes(RECOVERY.into()));
        Ok(State { debt, recovery })
    }

    /// The commits completed since the last scan, in order, each applied exactly once. The first valid header after
    /// an E baseline is the initial epoch; any other change of the header, a shorter file or a removed WAL is
    /// `audit inconclusive:` (delta §1.3). Each scan resumes from the last applied commit and its checksum, so a
    /// tail seen earlier but never committed is walked again, never replayed.
    pub fn scan(&mut self) -> Result<Vec<Commit>, String> {
        let io = |e: std::io::Error| format!("audit inconclusive: read the WAL: {e}");
        let file = match fs::File::open(&self.wal) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound && self.epoch.is_none() => {
                return Ok(Vec::new());
            }
            Err(e) => return Err(io(e)),
        };
        let len = file.metadata().map_err(io)?.len();
        if len == 0 && self.epoch.is_none() {
            return Ok(Vec::new());
        }
        let mut head = [0; 32];
        let read = read_at(&file, &mut head, 0).map_err(io)?;
        let h = header(&head[..read])?;
        match self.epoch {
            None if h.page == self.page => {
                (self.epoch, self.initial, self.end, self.sum) = (Some(h), true, 32, h.sum);
            }
            Some(epoch) if epoch == h => {}
            epoch => {
                return Err(format!(
                    "audit inconclusive: the WAL epoch changed from {epoch:?} to {h:?}"
                ));
            }
        }
        if len < self.end {
            return Err(format!(
                "audit inconclusive: the WAL has {len} bytes, under its audited extent {}",
                self.end
            ));
        }
        let mut rest = vec![0; (len - self.end) as usize];
        let read = read_at(&file, &mut rest, self.end).map_err(io)?;
        rest.truncate(read);
        let mut out = Vec::new();
        for txn in transactions(&h, &rest, self.end, self.sum).0 {
            let bytes = txn.end - self.end;
            self.apply(txn);
            self.commits += 1;
            out.push(Commit {
                state: self.state()?,
                bytes,
            });
        }
        Ok(out)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Null,
    Int(i64),
    Bytes(Vec<u8>),
}

/// The first `columns` fields of every row of the index b-tree at `root` (interior 0x02 and leaf 0x0A pages). Each
/// consumed field must lie in its cell's local payload: overflow pages are not followed, so a field outside the local
/// payload is an error, never an absent row.
pub fn rows(
    load: &dyn Fn(u32) -> Result<Vec<u8>, String>,
    usable: usize,
    root: u32,
    columns: usize,
) -> Result<Vec<Vec<Value>>, String> {
    let mut out = Vec::new();
    let mut stack = vec![(root, 0)];
    while let Some((pgno, depth)) = stack.pop() {
        if depth > 32 {
            return Err("audit inconclusive: a b-tree deeper than 32 levels".into());
        }
        let page = load(pgno)?;
        let get = |at: usize, n: usize| {
            page.get(at..at + n)
                .ok_or_else(|| format!("audit inconclusive: page {pgno} is cut at {at}"))
        };
        let h = if pgno == 1 { 100 } else { 0 };
        let interior = match get(h, 1)?[0] {
            0x02 => true,
            0x0a => false,
            kind => {
                return Err(format!(
                    "audit inconclusive: page {pgno} has b-tree type {kind:#x}, not an index page"
                ));
            }
        };
        let cells = usize::from(u16::from_be_bytes(get(h + 3, 2)?.try_into().unwrap()));
        let pointers = h + if interior { 12 } else { 8 };
        if interior {
            stack.push((be32(get(h + 8, 4)?, 0), depth + 1));
        }
        for i in 0..cells {
            let mut at = usize::from(u16::from_be_bytes(
                get(pointers + 2 * i, 2)?.try_into().unwrap(),
            ));
            if interior {
                stack.push((be32(get(at, 4)?, 0), depth + 1));
                at += 4;
            }
            let (payload, n) = varint(page.get(at..).unwrap_or_default())?;
            at += n;
            let local = local_size(payload as usize, usable);
            out.push(
                fields(get(at, local)?, columns)
                    .map_err(|e| format!("{e} (page {pgno}, cell {i})"))?,
            );
        }
    }
    Ok(out)
}

/// The bytes of an index b-tree cell's payload stored on its page (SQLite file format, "B-tree Pages").
fn local_size(payload: usize, usable: usize) -> usize {
    let max = (usable - 12) * 64 / 255 - 23;
    if payload <= max {
        return payload;
    }
    let min = (usable - 12) * 32 / 255 - 23;
    let k = min + (payload - min) % (usable - 4);
    if k <= max { k } else { min }
}

fn varint(bytes: &[u8]) -> Result<(u64, usize), String> {
    let mut value = 0u64;
    for i in 0..9 {
        let byte = *bytes.get(i).ok_or("audit inconclusive: a varint is cut")?;
        if i == 8 {
            return Ok(((value << 8) | u64::from(byte), 9));
        }
        value = (value << 7) | u64::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Ok((value, i + 1));
        }
    }
    unreachable!()
}

/// The first `columns` fields of the record whose local payload is `local`.
pub fn fields(local: &[u8], columns: usize) -> Result<Vec<Value>, String> {
    let outside = || "audit inconclusive: a consumed field exceeds the local payload".to_string();
    let (size, mut at) = varint(local)?;
    let size = usize::try_from(size).map_err(|_| outside())?;
    if size > local.len() {
        return Err(outside());
    }
    let (mut body, mut out) = (size, Vec::new());
    while out.len() < columns {
        if at >= size {
            return Err("audit inconclusive: a record has fewer fields than consumed".into());
        }
        let (kind, n) = varint(&local[at..size])?;
        at += n;
        let len = match kind {
            0 | 8 | 9 => 0,
            1..=4 => kind as usize,
            5 => 6,
            6 | 7 => 8,
            10 | 11 => return Err(format!("audit inconclusive: serial type {kind}")),
            _ => (kind as usize - 12) / 2,
        };
        let bytes = local.get(body..body + len).ok_or_else(outside)?;
        body += len;
        out.push(match kind {
            0 => Value::Null,
            8 => Value::Int(0),
            9 => Value::Int(1),
            1..=6 => Value::Int(
                bytes
                    .iter()
                    .fold(if bytes[0] & 0x80 != 0 { -1 } else { 0 }, |v, b| {
                        (v << 8) | i64::from(*b)
                    }),
            ),
            7 => return Err("audit inconclusive: a float field".into()),
            _ => Value::Bytes(bytes.to_vec()),
        });
    }
    Ok(out)
}
