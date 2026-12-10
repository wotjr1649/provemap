//! Versioned data and consistency assertions shared by both A4 stress runs.

use provemap_engine::model::{
    Edge, EdgeKind, FileFacts, FileRecord, Site, SiteKey, Span, Status, Symbol, SymbolKey,
};
use provemap_engine::store::{self, MinVersion, Reader, Writer};
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// A fresh directory under the target tmp dir, with a non-ASCII component.
pub fn dir(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("저장소")
        .join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub fn symbol(name: &str, at: u32) -> Symbol {
    Symbol {
        kind: "function".into(),
        name: name.into(),
        qualified_name: format!("m::{name}"),
        name_span: Span {
            start: at + 3,
            end: at + 3 + name.len() as u32,
        },
        item_span: Span {
            start: at,
            end: at + 20,
        },
        signature: None,
        visibility: Some("pub".into()),
        attributes: vec![],
        parent: None,
    }
}

pub fn file(path: &str, hash: &str) -> FileRecord {
    FileRecord {
        path: path.into(),
        language: Some("rust".into()),
        encoding: "utf-8".into(),
        size: 100,
        mtime_ns: 0,
        hash: hash.into(),
        parse_status: "ok".into(),
        error_ranges: vec![],
    }
}

pub const FILES: [&str; 3] = ["src/a.rs", "src/b.rs", "docs/한글.md"];
pub const SITE: Span = Span {
    start: 1000,
    end: 1004,
};

fn symbols_per_file(version: u64) -> usize {
    1 + (version % 5) as usize
}

/// The facts of version `v`: symbol names carry the version, so a reader can check an answer against its version.
pub fn version_facts(path: &str, v: u64) -> FileFacts {
    FileFacts {
        file: file(path, &format!("{v:064x}")),
        symbols: (0..symbols_per_file(v))
            .map(|i| symbol(&format!("s{v}_{i}"), i as u32 * 30))
            .collect(),
        sites: vec![Site {
            span: SITE,
            kind: "call".into(),
            name: format!("s{v}_0"),
            qualifier: None,
        }],
        anchors: vec![],
    }
}

pub fn key(path: &str, name: &str, ordinal: u32) -> SymbolKey {
    SymbolKey {
        path: path.into(),
        kind: "function".into(),
        qualified_name: format!("m::{name}"),
        ordinal,
    }
}

pub fn resolved(path: &str, span: Span, target: SymbolKey) -> Edge {
    Edge {
        site: SiteKey {
            path: path.into(),
            span,
            kind: "call".into(),
        },
        kind: EdgeKind::Calls,
        status: Status::Resolved,
        reason: None,
        decider: "test".into(),
        count: None,
        targets: vec![target],
    }
}

pub fn sqlite_failure(error: &rusqlite::Error) -> String {
    // The raw rusqlite message or InvalidPath can contain the absolute fixture path.
    match error.sqlite_error() {
        Some(code) => format!(
            "SQLite {:?} (primary {}, extended {})",
            code.code,
            code.extended_code & 0xff,
            code.extended_code
        ),
        None if matches!(error, rusqlite::Error::InvalidPath(_)) => "invalid SQLite path".into(),
        None => "SQLite error without a result code".into(),
    }
}

fn store_failure(error: &store::StoreError) -> String {
    match error {
        store::StoreError::Sqlite(error) => sqlite_failure(error),
        store::StoreError::Io(error) => match error.raw_os_error() {
            Some(code) => format!("OS error {code}"),
            None => format!("I/O error {:?}", error.kind()),
        },
        store::StoreError::Invalid(_) => "invalid graph facts or version".into(),
        store::StoreError::Incompatible(_) => "incompatible store".into(),
        store::StoreError::NotInitialized => "store not initialized".into(),
        store::StoreError::Corrupt(_) => "corrupt database".into(),
        store::StoreError::Cleanup(_) => "could not confirm transaction cleanup".into(),
        store::StoreError::DiscoveryUnavailable => "discovery unavailable".into(),
        store::StoreError::InputPending(_) => "input pending".into(),
        store::StoreError::WatchPayload => "watcher path payload exhausted".into(),
        store::StoreError::WatchUnverified => "watcher identity evidence did not verify".into(),
        store::StoreError::WatchBackend(_) => "watch backend failed".into(),
        store::StoreError::Maintenance { version, error } => {
            format!(
                "checkpoint failed after commit {version}: {}",
                store_failure(error)
            )
        }
    }
}

#[track_caller]
pub fn fixture_store<T>(result: store::Result<T>, operation: &str) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("graph.db: {operation}: {}", store_failure(&error)),
    }
}

pub fn commit_version(w: &mut Writer) -> u64 {
    commit_version_checking(w, |_| {})
}

fn commit_version_checking(w: &mut Writer, check: impl FnOnce(&Connection)) -> u64 {
    let v = fixture_store(w.graph_version(), "read writer version") + 1;
    let mut tx = fixture_store(w.begin(), "begin writer transaction");
    check(tx.conn());
    for path in FILES {
        fixture_store(
            tx.replace_file(&version_facts(path, v)),
            "replace version facts",
        );
        fixture_store(
            tx.set_edge(&resolved(path, SITE, key(path, &format!("s{v}_0"), 0))),
            "set version edge",
        );
    }
    let committed = fixture_store(tx.commit(), "commit version");
    assert_eq!(committed, v);
    v
}

/// Checks one answer: every fact belongs to the answer's version (the per-version checksum of A4 (a)).
pub fn check_answer(c: &rusqlite::Connection, version: u64) -> store::Result<()> {
    let names: Vec<String> = c
        .prepare("SELECT name FROM symbols")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let edges: i64 = c.query_row(
        "SELECT count(*) FROM edges e JOIN edge_targets t USING (site_path, site_start, site_end, site_kind)
         WHERE t.qualified_name = 'm::s' || ?1 || '_0'",
        [version as i64],
        |r| r.get(0),
    )?;
    let hashes: i64 = c.query_row(
        "SELECT count(*) FROM files WHERE hash = printf('%064x', ?1)",
        [version as i64],
        |r| r.get(0),
    )?;
    let expected = if version == 0 {
        0
    } else {
        FILES.len() * symbols_per_file(version)
    };
    let prefix = format!("s{version}_");
    let ok = names.len() == expected
        && names.iter().all(|n| n.starts_with(&prefix))
        && edges == if version == 0 { 0 } else { FILES.len() as i64 }
        && hashes == if version == 0 { 0 } else { FILES.len() as i64 };
    if !ok {
        return Err(store::StoreError::Invalid(format!(
            "answer at version {version} mixes versions: {names:?}"
        )));
    }
    Ok(())
}

/// The version an answer's data belongs to, read from the data alone, after checking all of it agrees.
pub fn facts_version(c: &rusqlite::Connection) -> store::Result<u64> {
    let hashes: Vec<String> = c
        .prepare("SELECT DISTINCT hash FROM files")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let version = match hashes.as_slice() {
        [] => 0,
        [one] => {
            u64::from_str_radix(one, 16).map_err(|e| store::StoreError::Invalid(e.to_string()))?
        }
        _ => {
            return Err(store::StoreError::Invalid(format!(
                "files of several versions: {hashes:?}"
            )));
        }
    };
    check_answer(c, version)?;
    Ok(version)
}

pub fn run_a4(d: &Path, check_vfs: impl Fn(&Connection) + Sync) -> u64 {
    let mut w =
        fixture_store(Writer::open(d), "open A4 writer").expect("a4/graph.db: writer lease");
    let epoch = fixture_store(w.db_epoch(), "read database epoch");
    let stop = AtomicBool::new(false);
    let committed = AtomicU64::new(0);
    let (max_wal, results) = std::thread::scope(|scope| {
        // Stop readers before the scope joins them if the writer or a reader panics.
        struct StopReaders<'a>(&'a AtomicBool);
        impl Drop for StopReaders<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let _stop_on_unwind = StopReaders(&stop);
        let readers: Vec<_> = (0..4)
            .map(|n| {
                let (stop, committed, epoch, check_vfs) = (&stop, &committed, &epoch, &check_vfs);
                scope.spawn(move || {
                    let mut r = fixture_store(Reader::open(d), "open A4 reader");
                    let (mut answers, mut last, mut waits) = (0u64, 0u64, 0u64);
                    while !stop.load(Ordering::Relaxed) {
                        let query = |conn: &Connection| {
                            if answers == 0 {
                                check_vfs(conn);
                            }
                            facts_version(conn)
                        };
                        let a = if answers % 10 == n {
                            // read your writes: ask for a version the writer has not committed yet
                            let min = MinVersion {
                                db_epoch: epoch.clone(),
                                graph_version: committed.load(Ordering::SeqCst) + 2,
                            };
                            let a = fixture_store(
                                r.read_min(&min, Duration::from_millis(30), query),
                                "read and check minimum version",
                            );
                            waits += 1;
                            assert_eq!(
                                a.reached,
                                Some(a.graph_version >= min.graph_version),
                                "reached must be honest"
                            );
                            a
                        } else {
                            fixture_store(r.read(query), "read and check graph version")
                        };
                        // the answer's data belongs to the version the answer carries
                        assert_eq!(a.value, a.graph_version, "answer mixes versions");
                        assert_eq!(&a.db_epoch, epoch);
                        assert!(a.graph_version >= last, "versions never go back");
                        last = a.graph_version;
                        answers += 1;
                    }
                    (answers, waits)
                })
            })
            .collect();
        let mut max_wal = 0;
        for step in 0..2000 {
            let v = commit_version_checking(&mut w, |conn| {
                if step == 0 {
                    check_vfs(conn);
                }
            });
            committed.store(v, Ordering::SeqCst);
            max_wal = max_wal.max(std::fs::metadata(d.join("graph.db-wal")).map_or(0, |m| m.len()));
        }
        stop.store(true, Ordering::Relaxed);
        let results: Vec<(u64, u64)> = readers.into_iter().map(|t| t.join().unwrap()).collect();
        (max_wal, results)
    });
    assert_eq!(
        fixture_store(w.graph_version(), "read final writer version"),
        2000
    );
    assert!(max_wal < 256 << 20, "WAL reached {max_wal} bytes");
    for (answers, waits) in &results {
        assert!(
            *answers >= 50 && *waits >= 5,
            "reader made too few reads: {results:?}"
        );
    }
    eprintln!(
        "A4 (a): 2000 versions, readers {results:?} (answers, min_version waits), max WAL {max_wal} bytes"
    );
    max_wal
}
