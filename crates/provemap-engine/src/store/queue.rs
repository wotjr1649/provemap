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
    #[cfg(test)]
    crate::watch::trace::marker_written();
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

/// The native-debt roles a completion covers (§2.5): every role after a covering full recovery, otherwise Old (its own
/// stat walk) and the roles listed per identity.
#[derive(Default)]
pub(crate) struct Covered {
    pub all: bool,
    pub roles: std::collections::BTreeMap<String, u8>,
}

/// [complete_covering] with no coverage beyond the completion's own stat walk.
#[cfg(test)]
pub(super) fn complete(
    conn: &Connection,
    full: bool,
    watch: bool,
    attempted: &BTreeSet<String>,
    failed: &BTreeSet<String>,
) -> Result<()> {
    complete_covering(conn, full, watch, attempted, failed, &Covered::default())
}

/// Completes queued work. A completed watch row with native debt loses only its covered role bits and stays queued
/// while any bit remains.
pub(super) fn complete_covering(
    conn: &Connection,
    full: bool,
    watch: bool,
    attempted: &BTreeSet<String>,
    failed: &BTreeSet<String>,
    covered: &Covered,
) -> Result<()> {
    if full || watch {
        // These are committed failure identities, not a copy of either work queue.
        let failed = serde_json::to_string(failed)
            .map_err(|error| StoreError::Invalid(error.to_string()))?;
        let roles = serde_json::to_string(&covered.roles)
            .map_err(|error| StoreError::Invalid(error.to_string()))?;
        const DONE: &str = "identity IN (SELECT identity FROM queue WHERE (?1 OR active)
            AND identity NOT IN (SELECT value FROM json_each(?2)))";
        // An old role (8) is covered by any watch completion: its stat obligation is carried by `watch_stat_pending`.
        const MASK: &str = "(CASE WHEN ?3 THEN 15 ELSE 8 | COALESCE((SELECT value FROM json_each(?4) WHERE key = identity), 0) END)";
        conn.execute(
            &format!("DELETE FROM native_debt WHERE {DONE} AND roles & ~{MASK} = 0"),
            params![full, failed, covered.all, roles],
        )?;
        conn.execute(
            &format!("UPDATE native_debt SET roles = roles & ~{MASK} WHERE {DONE}"),
            params![full, failed, covered.all, roles],
        )?;
        conn.execute(
            "DELETE FROM queue WHERE (?1 OR active) AND identity NOT IN (SELECT value FROM json_each(?2))
             AND identity NOT IN (SELECT identity FROM native_debt)",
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
    use crate::store::native::{Endpoint, Kind, NativeId, Registration, Role};
    use crate::store::{Reader, Writer, completion, new_epoch, queued_path, queued_paths};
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
            crate::store::retire_test_dir(&self.0);
        }
    }

    fn inspect<T>(dir: &Fixture, query: impl FnOnce(&Connection) -> Result<T>) -> T {
        Reader::open(&dir.0).unwrap().read(query).unwrap().value
    }

    fn revision15_entry(path: &str, role: Role) -> (String, Registration, Endpoint) {
        (
            path.into(),
            Registration {
                volume: [1, 0, 0, 0, 0, 0, 0, 0],
                root_id: [2; 16],
                generation: 7,
            },
            Endpoint {
                role,
                id: NativeId {
                    volume: [1, 0, 0, 0, 0, 0, 0, 0],
                    file_id: [3; 16],
                },
                parent_id: [4; 16],
                kind: Kind::File,
            },
        )
    }

    fn revision15_register(
        writer: &mut Writer,
        entries: &[(String, Registration, Endpoint)],
    ) -> bool {
        let mut tx = writer.begin().unwrap();
        let fits = tx.register_native(entries).unwrap();
        tx.finish().unwrap();
        fits
    }

    /// The persisted tuple of a path: file ID, parent ID, kind and uncovered-role bits.
    fn revision15_tuple(dir: &Fixture, path: &str) -> Option<(Vec<u8>, Vec<u8>, i64, i64)> {
        let identity = path_identity(path);
        inspect(dir, |conn| {
            Ok(conn
                .query_row(
                    "SELECT file_id, parent_id, kind, roles FROM native_debt WHERE identity = ?1",
                    [identity],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?)
        })
    }

    fn revision15_tuples(dir: &Fixture) -> i64 {
        inspect(dir, |conn| {
            Ok(conn.query_row("SELECT count(*) FROM native_debt", [], |row| row.get(0))?)
        })
    }

    #[test]
    fn revision15_native_debt_tuple_persists_with_watch_registration() {
        let (dir, mut writer) = Fixture::open();
        assert!(revision15_register(
            &mut writer,
            &[revision15_entry("a.toy", Role::Content)]
        ));
        assert_eq!(
            writer.queue_origins(&path_identity("a.toy")).unwrap(),
            WATCH
        );
        assert_eq!(
            revision15_tuple(&dir, "a.toy"),
            Some((
                vec![3; 16],
                vec![4; 16],
                Kind::File as i64,
                Role::Content as i64
            ))
        );
        assert!(
            writer
                .register_watch(&BTreeSet::from(["b.toy".into()]))
                .unwrap()
        );
        assert_eq!(revision15_tuple(&dir, "b.toy"), None);
        assert_eq!(revision15_tuples(&dir), 1);
    }

    #[test]
    fn revision15_compatible_content_and_file_target_merge_roles() {
        let (dir, mut writer) = Fixture::open();
        // Coalesced in one registration, then a separate one.
        assert!(revision15_register(
            &mut writer,
            &[
                revision15_entry("a.toy", Role::FileTarget),
                revision15_entry("a.toy", Role::Content),
            ]
        ));
        assert!(revision15_register(
            &mut writer,
            &[revision15_entry("b.toy", Role::FileTarget)]
        ));
        assert!(revision15_register(
            &mut writer,
            &[revision15_entry("b.toy", Role::Content)]
        ));
        let both = (Role::Content as i64) | (Role::FileTarget as i64);
        for path in ["a.toy", "b.toy"] {
            assert_eq!(
                revision15_tuple(&dir, path).map(|tuple| tuple.3),
                Some(both),
                "{path}"
            );
        }
        assert_eq!(revision15_tuples(&dir), 2);
        assert!(!inspect(&dir, completion).discovery_pending);
    }

    #[test]
    fn revision15_contradictory_tuple_components_collapse_debt() {
        type Change = fn(&mut (String, Registration, Endpoint));
        let changes: [(&str, Change); 11] = [
            ("file id", |e| e.2.id.file_id[15] ^= 1),
            ("file id byte 0", |e| e.2.id.file_id[0] ^= 1),
            ("parent id", |e| e.2.parent_id[15] ^= 1),
            ("parent id byte 0", |e| e.2.parent_id[0] ^= 1),
            ("generation", |e| e.1.generation += 1),
            ("root", |e| e.1.root_id[15] ^= 1),
            ("root byte 0", |e| e.1.root_id[0] ^= 1),
            ("volume high byte", |e| e.2.id.volume[7] = 9),
            ("registration volume byte 0", |e| e.1.volume[0] ^= 2),
            ("registration volume high byte", |e| e.1.volume[7] = 9),
            ("kind", |e| e.2.kind = Kind::Dir),
        ];
        for (case, change) in changes {
            let (dir, mut writer) = Fixture::open();
            writer.set_queue(&["other.toy".into()]).unwrap();
            let mut tx = writer.begin().unwrap();
            tx.set_meta("failed_inputs", r#"[["locked.toy","io_error"]]"#)
                .unwrap();
            tx.finish().unwrap();
            assert!(
                revision15_register(&mut writer, &[revision15_entry("a.toy", Role::Content)]),
                "{case}"
            );
            assert_eq!(revision15_tuples(&dir), 1, "{case}");
            let mut contradictory = revision15_entry("a.toy", Role::Content);
            change(&mut contradictory);
            assert!(
                !revision15_register(&mut writer, &[contradictory]),
                "{case}"
            );
            let health = inspect(&dir, completion);
            assert!(health.discovery_pending, "{case}");
            assert_eq!(health.failed_inputs.len(), 1, "{case}");
            assert_eq!(inspect(&dir, usage), (0, 0), "{case}");
            assert_eq!(inspect(&dir, queued_paths), ["other.toy"], "{case}");
            assert_eq!(revision15_tuples(&dir), 0, "{case}");
        }
    }

    #[test]
    fn revision15_set_queue_and_quota_collapse_preserve_native_obligations() {
        // Replace-all with watch debt sets recovery and drops only the watch tuples.
        let (dir, mut writer) = Fixture::open();
        assert!(revision15_register(
            &mut writer,
            &[revision15_entry("a.toy", Role::Content)]
        ));
        assert_eq!(revision15_tuples(&dir), 1);
        writer.set_queue(&["x.toy".into()]).unwrap();
        assert!(inspect(&dir, completion).discovery_pending);
        assert_eq!(inspect(&dir, queued_paths), ["x.toy"]);
        assert_eq!(revision15_tuples(&dir), 0);

        // The 4,096-row overflow collapses the same way.
        let (dir, mut writer) = Fixture::open();
        writer.set_queue(&["other.toy".into()]).unwrap();
        assert!(revision15_register(
            &mut writer,
            &[revision15_entry("a.toy", Role::Content)]
        ));
        assert_eq!(revision15_tuples(&dir), 1);
        let excess: BTreeSet<String> = (0..MAX_PATHS).map(|n| format!("w{n}.toy")).collect();
        assert!(!writer.register_watch(&excess).unwrap());
        assert_eq!(inspect(&dir, usage), (0, 0));
        assert_eq!(inspect(&dir, queued_paths), ["other.toy"]);
        assert_eq!(revision15_tuples(&dir), 0);

        // Origin transitions: 3 -> 1 keeps the tuple with the watch bit, 3 -> 2 drops it.
        let (dir, mut writer) = Fixture::open();
        writer.set_queue(&["c.toy".into()]).unwrap();
        assert!(revision15_register(
            &mut writer,
            &[
                revision15_entry("c.toy", Role::Content),
                revision15_entry("d.toy", Role::Content),
            ]
        ));
        let c = path_identity("c.toy");
        assert_eq!(writer.queue_origins(&c).unwrap(), 3);
        let tx = writer.begin().unwrap();
        complete(
            tx.conn(),
            false,
            false,
            &BTreeSet::from([c.clone()]),
            &BTreeSet::new(),
        )
        .unwrap();
        tx.finish().unwrap();
        assert_eq!(writer.queue_origins(&c).unwrap(), WATCH);
        assert!(revision15_tuple(&dir, "c.toy").is_some());
        writer.register(&["c.toy".into()]).unwrap();
        assert_eq!(writer.queue_origins(&c).unwrap(), 3);
        writer.mark_watch_loss().unwrap();
        assert_eq!(writer.queue_origins(&c).unwrap(), 2);
        assert_eq!(revision15_tuple(&dir, "c.toy"), None);
        assert_eq!(revision15_tuple(&dir, "d.toy"), None);
        assert_eq!(revision15_tuples(&dir), 0);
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
