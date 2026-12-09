use super::{Result, StoreError, WriteTxn};
use crate::index::path_identity;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeSet;

pub(crate) const MAX_PATHS: usize = 4096;
pub(crate) const MAX_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const WATCH: u8 = 1;
const OTHER: u8 = 2;
pub(super) const RECOVERY: &str = "watch_recovery_pending";

pub(crate) fn set_recovery(conn: &Connection, pending: bool) -> Result<()> {
    if pending {
        conn.execute(
            "INSERT OR REPLACE INTO meta VALUES (?1, 'true')",
            [RECOVERY],
        )?;
        conn.execute("DELETE FROM queue WHERE origins = 1", [])?;
        conn.execute(
            "UPDATE queue SET origins = 2, active = 0 WHERE origins = 3",
            [],
        )?;
    } else {
        conn.execute("DELETE FROM meta WHERE key = ?1", [RECOVERY])?;
    }
    Ok(())
}

pub(super) fn usage(conn: &Connection) -> Result<(i64, i64)> {
    Ok(conn.query_row(
        "SELECT count(*), coalesce(sum(length(CAST(path AS BLOB))), 0) FROM queue WHERE origins & 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

pub(super) fn register<'a>(
    tx: &WriteTxn<'_>,
    paths: impl IntoIterator<Item = &'a str>,
    watch: bool,
) -> Result<bool> {
    let conn = tx.conn();
    let mut insert = conn.prepare_cached(
        "INSERT INTO queue (identity, path, origins, active) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (identity) DO UPDATE SET origins = origins | excluded.origins,
             active = active | excluded.active",
    )?;
    let mut known = conn.prepare_cached(
        "SELECT origins, length(CAST(path AS BLOB)) FROM queue WHERE identity = ?1",
    )?;
    let (mut count, mut bytes) = if watch { usage(conn)? } else { (0, 0) };
    let origin = if watch { WATCH } else { OTHER };
    for path in paths {
        let identity = path_identity(path);
        if watch {
            let (bits, size) = known
                .query_row([&identity], |row| Ok((row.get::<_, u8>(0)?, row.get(1)?)))
                .optional()?
                .unwrap_or((0, path.len() as i64));
            if bits & WATCH == 0 {
                count += 1;
                if count > MAX_PATHS as i64 || bytes.saturating_add(size) > MAX_BYTES as i64 {
                    set_recovery(conn, true)?;
                    return Ok(false);
                }
                bytes += size;
            }
        }
        insert.execute(params![identity, path, origin, watch])?;
    }
    Ok(true)
}

pub(super) fn matched(conn: &Connection, identity: &str) -> Result<Option<String>> {
    Ok(conn
        .prepare_cached("SELECT path FROM queue WHERE identity = ?1")?
        .query_row([identity], |row| row.get(0))
        .optional()?)
}

pub(super) fn origins(conn: &Connection, identity: &str) -> Result<u8> {
    Ok(conn
        .prepare_cached("SELECT origins FROM queue WHERE identity = ?1")?
        .query_row([identity], |row| row.get(0))
        .optional()?
        .unwrap_or(0))
}

pub(super) fn active(conn: &Connection, identity: &str) -> Result<bool> {
    Ok(conn
        .prepare_cached("SELECT active FROM queue WHERE identity = ?1")?
        .query_row([identity], |row| row.get(0))
        .optional()?
        .unwrap_or(false))
}

pub(super) fn visit(
    conn: &Connection,
    watch: bool,
    mut visit: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    let sql = if watch {
        "SELECT path FROM queue WHERE origins & 1 AND active ORDER BY identity"
    } else {
        "SELECT path FROM queue ORDER BY identity"
    };
    let mut stmt = conn.prepare_cached(sql)?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let path = row
            .get_ref(0)?
            .as_str()
            .map_err(|error| StoreError::Corrupt(format!("invalid watcher queue path: {error}")))?;
        visit(path)?;
    }
    Ok(())
}

pub(super) fn complete(
    conn: &Connection,
    full: bool,
    watch: bool,
    attempted: &BTreeSet<String>,
    failed: &BTreeSet<String>,
) -> Result<()> {
    if full || watch {
        // These are committed failure identities, not a copy of either work queue.
        let failed = serde_json::to_string(failed)
            .map_err(|error| StoreError::Invalid(error.to_string()))?;
        conn.execute(
            "DELETE FROM queue WHERE (?1 OR active) AND identity NOT IN (SELECT value FROM json_each(?2))",
            params![full, failed],
        )?;
    }
    if !full {
        let mut remove =
            conn.prepare_cached("DELETE FROM queue WHERE identity = ?1 AND origins = 2")?;
        let mut keep_watch = conn
            .prepare_cached("UPDATE queue SET origins = 1 WHERE identity = ?1 AND origins = 3")?;
        for identity in attempted.difference(failed) {
            remove.execute([identity])?;
            keep_watch.execute([identity])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Reader, Writer, completion, new_epoch, queued_path, queued_paths};
    use std::fs;
    use std::path::PathBuf;

    struct Fixture(PathBuf);

    impl Fixture {
        fn open() -> (Self, Writer) {
            let dir = Self(std::env::temp_dir().join(format!("provemap-queue-{}", new_epoch())));
            let writer = Writer::open(&dir.0).unwrap().unwrap();
            (dir, writer)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn inspect<T>(dir: &Fixture, query: impl FnOnce(&Connection) -> Result<T>) -> T {
        Reader::open(&dir.0).unwrap().read(query).unwrap().value
    }

    #[test]
    fn disjoint_waves_and_overlap_count_toward_the_exact_row_limit() {
        let (dir, mut writer) = Fixture::open();
        writer
            .set_queue(&["other.toy".into(), "Ä.toy".into()])
            .unwrap();
        for wave in 0..4 {
            let paths = (0..1024)
                .map(|n| {
                    if wave == 0 && n == 0 {
                        "Ä.toy".into()
                    } else {
                        format!("w{wave}-{n}.toy")
                    }
                })
                .collect();
            assert!(writer.register_watch(&paths).unwrap());
            assert_eq!(inspect(&dir, usage).0, (wave + 1) * 1024);
        }
        let overlap = path_identity("Ä.toy");
        assert_eq!(writer.queue_origins(&overlap).unwrap(), 3);
        if cfg!(windows) {
            assert_eq!(
                inspect(&dir, |c| queued_path(c, "ä.toy")).as_deref(),
                Some("Ä.toy")
            );
        }
        let before = inspect(&dir, completion);
        assert_eq!(before.queued_count, MAX_PATHS as i64 + 1);
        assert!(!before.discovery_pending);
        let excess = BTreeSet::from(["other.toy".into(), "too-much.toy".into()]);
        assert!(!writer.register_watch(&excess).unwrap());
        assert_eq!(inspect(&dir, usage), (0, 0));
        assert_eq!(inspect(&dir, queued_paths), ["other.toy", "Ä.toy"]);
        assert!(inspect(&dir, completion).discovery_pending);
        assert_eq!(writer.queue_origins(&overlap).unwrap(), 2);
        assert_eq!(
            writer.queue_origins(&path_identity("other.toy")).unwrap(),
            2
        );
    }

    #[test]
    fn exact_utf8_bytes_include_overlap_and_survive_rollback() {
        let (dir, mut writer) = Fixture::open();
        let prefix = "한".repeat(340);
        let first: BTreeSet<_> = (0..4096).map(|n| format!("{prefix}{n:04x}")).collect();
        let excess: BTreeSet<_> = ["first-over".into()].into();
        writer.set_queue(&["preserved".into()]).unwrap();
        assert!(writer.register_watch(&first).unwrap());
        assert_eq!(inspect(&dir, usage), (4096, MAX_BYTES as i64));
        // First-over-bytes with fewer than 4096 entries, while adding a watch bit to a general row.
        writer.mark_watch_loss().unwrap();
        let long: BTreeSet<_> = (0..2048)
            .map(|n| format!("{prefix}{prefix}abcd{n:04x}"))
            .collect();
        assert!(writer.register_watch(&long).unwrap());
        assert_eq!(inspect(&dir, usage), (2048, MAX_BYTES as i64));
        writer
            .register(&excess.iter().cloned().collect::<Vec<_>>())
            .unwrap();

        let conn = Connection::open(dir.0.join("graph.db")).unwrap();
        conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        let error = writer.register_watch(&excess).unwrap_err();
        assert!(error.is_busy());
        writer.confirm_cleanup().unwrap();
        assert_eq!(inspect(&dir, usage), (2048, MAX_BYTES as i64));
        conn.execute_batch("ROLLBACK").unwrap();
        assert!(!writer.register_watch(&excess).unwrap());
        assert_eq!(inspect(&dir, queued_paths), ["first-over", "preserved"]);
        assert_eq!(inspect(&dir, usage), (0, 0));
    }

    #[test]
    fn replace_all_marks_new_unknown_scope_and_preserves_committed_failures() {
        let (dir, mut writer) = Fixture::open();
        let mut tx = writer.begin().unwrap();
        tx.set_meta("failed_inputs", r#"[["locked.toy","io_error"]]"#)
            .unwrap();
        tx.finish().unwrap();
        assert!(
            writer
                .register_watch(&BTreeSet::from(["watch.toy".into()]))
                .unwrap()
        );
        assert!(!inspect(&dir, completion).discovery_pending);
        writer.set_queue(&[]).unwrap();
        let health = inspect(&dir, completion);
        assert!(health.discovery_pending);
        assert_eq!(health.queued_count, 0);
        assert_eq!(health.failed_inputs.len(), 1);
        assert_eq!(health.index_state(), "building");
        assert!(inspect(&dir, queued_paths).is_empty());
    }

    #[test]
    fn completing_only_the_general_origin_leaves_watch_quota_and_inactive_work() {
        let (dir, mut writer) = Fixture::open();
        let old = BTreeSet::from(["old.toy".into()]);
        writer.set_queue(&["old.toy".into()]).unwrap();
        assert!(writer.register_watch(&old).unwrap());
        let tx = writer.begin().unwrap();
        let identity = path_identity("old.toy");
        complete(
            tx.conn(),
            false,
            false,
            &BTreeSet::from([identity.clone()]),
            &BTreeSet::new(),
        )
        .unwrap();
        tx.finish().unwrap();
        assert_eq!(writer.queue_origins(&identity).unwrap(), WATCH);
        assert_eq!(inspect(&dir, usage), (1, "old.toy".len() as i64));

        assert!(
            writer
                .register_watch(&BTreeSet::from(["new.toy".into()]))
                .unwrap()
        );
        let tx = writer.begin().unwrap();
        complete(tx.conn(), false, true, &BTreeSet::new(), &BTreeSet::new()).unwrap();
        tx.finish().unwrap();
        assert_eq!(inspect(&dir, queued_paths), ["old.toy"]);
        assert_eq!(inspect(&dir, usage), (1, "old.toy".len() as i64));
    }
}
