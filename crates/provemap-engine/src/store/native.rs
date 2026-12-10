//! Revision-15 private store state: committed native identity provenance (`native_ids`), native WATCH debt tuples
//! (`native_debt`), the stat-health marker and metadata-only commits (docs/architecture.md §5, §14).
// Some readers (the non-reserving `native_paths`, `native_id` lookups) serve only tests.
#![allow(dead_code)]

use super::queue;
use super::{Result, StoreError, WriteTxn, invalid, read_version};
use crate::index::path_identity;
use crate::model::FileFacts;
use rusqlite::{Connection, OptionalExtension, params};

/// Registration volume, root ID, generation, volume, file ID, parent ID and kind, compared byte for byte.
type Tuple = (Vec<u8>, Vec<u8>, i64, Vec<u8>, Vec<u8>, Vec<u8>, i64);

/// A volume serial and a file ID, both full width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NativeId {
    pub volume: [u8; 8],
    pub file_id: [u8; 16],
}

/// The checked watch registration an endpoint was reported under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Registration {
    pub volume: [u8; 8],
    pub root_id: [u8; 16],
    pub generation: u64,
}

/// One role bit each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Role {
    Content = 1,
    FileTarget = 2,
    DirTarget = 4,
    Old = 8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Kind {
    File = 0,
    Dir = 1,
    Unknown = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub role: Role,
    pub id: NativeId,
    pub parent_id: [u8; 16],
    pub kind: Kind,
}

/// The unversioned stat-health marker: pending only while its value is `"true"`; clearing deletes the row.
pub(crate) const STAT_PENDING: &str = "watch_stat_pending";

/// A metadata-only COMMIT: `version` is the unchanged current graph version, for `Writer::checkpoint`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MetadataOutcome {
    pub version: u64,
}

/// The native map's validity marker: valid only while its value is `"true"`.
pub(crate) const MAP_VALID: &str = "native_map_valid";

/// At most two committed paths whose identity is `id`, read on the caller's snapshot.
pub(crate) fn native_paths(conn: &Connection, id: NativeId) -> Result<Vec<String>> {
    let mut stmt = conn
        .prepare_cached("SELECT path FROM native_ids WHERE volume = ?1 AND file_id = ?2 LIMIT 2")?;
    let paths = stmt
        .query_map(params![id.volume, id.file_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(paths)
}

/// The committed identity of `path`, if it has one.
pub(crate) fn native_id(conn: &Connection, path: &str) -> Result<Option<NativeId>> {
    let row: Option<(Vec<u8>, Vec<u8>)> = conn
        .prepare_cached("SELECT volume, file_id FROM native_ids WHERE path = ?1")?
        .query_row([path], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    Ok(row.and_then(|(volume, file_id)| {
        Some(NativeId {
            volume: volume.try_into().ok()?,
            file_id: file_id.try_into().ok()?,
        })
    }))
}

/// The reserving form of [native_paths] for the consumer (plan v3 §2.4): each path is read as a borrowed value and its
/// encoded length charged to `budget` (copy, folds, root and probe buffers, and the copies already taken) before its
/// owned copy; `None` reports budget pressure. At most two rows, from the caller's snapshot.
pub(crate) fn native_paths_reserved(
    conn: &Connection,
    id: NativeId,
    mut budget: crate::watch::budget::Payload,
    root_bytes: usize,
) -> Result<Option<Vec<String>>> {
    let mut stmt = conn
        .prepare_cached("SELECT path FROM native_ids WHERE volume = ?1 AND file_id = ?2 LIMIT 2")?;
    let mut rows = stmt.query(params![id.volume, id.file_id])?;
    let mut paths = vec![];
    while let Some(row) = rows.next()? {
        let path = row.get_ref(0)?.as_str().map_err(|error| {
            StoreError::Corrupt(format!("invalid native identity path: {error}"))
        })?;
        if !budget.reserve_probe(path.as_bytes(), root_bytes) || !budget.add(0, path.len()) {
            return Ok(None);
        }
        paths.push(path.to_owned());
    }
    Ok(Some(paths))
}

/// A watch attempt's debt load with A1's E2/E3 inputs, all from one read transaction.
#[derive(Clone, Debug, Default)]
pub(crate) struct DebtSnapshot {
    /// Each debt row with the registration its tuple was reported under.
    pub debt: std::collections::BTreeMap<String, (Debt, Registration)>,
    pub map_valid: Option<String>,
    /// The reserving lookup's row count for each File row owing only Content or FileTarget. Lookup pressure fails the
    /// whole load with `WatchPayload`, the existing whole-batch rule (A1 E2).
    pub rows: std::collections::BTreeMap<String, usize>,
}

/// One WATCH row's expected native tuple and its uncovered role bits, as the attempt's debt reader returns it (§2.5).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Debt {
    pub id: NativeId,
    pub parent_id: [u8; 16],
    pub kind: Kind,
    pub roles: u8,
}

impl super::Writer {
    /// Every native debt tuple by identity, read on one snapshot.
    pub(crate) fn native_debt(&self) -> Result<std::collections::BTreeMap<String, Debt>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT identity, volume, file_id, parent_id, kind, roles FROM native_debt",
        )?;
        let mut rows = stmt.query([])?;
        let mut debt = std::collections::BTreeMap::new();
        while let Some(row) = rows.next()? {
            let bytes = |i| -> Result<Vec<u8>> { Ok(row.get(i)?) };
            let corrupt = || StoreError::Corrupt("invalid native debt tuple".into());
            let kind = match row.get::<_, i64>(4)? {
                0 => Kind::File,
                1 => Kind::Dir,
                _ => Kind::Unknown,
            };
            debt.insert(
                row.get(0)?,
                Debt {
                    id: NativeId {
                        volume: bytes(1)?.try_into().map_err(|_| corrupt())?,
                        file_id: bytes(2)?.try_into().map_err(|_| corrupt())?,
                    },
                    parent_id: bytes(3)?.try_into().map_err(|_| corrupt())?,
                    kind,
                    roles: row.get(5)?,
                },
            );
        }
        Ok(debt)
    }

    /// The debt load of a watch attempt with what A1's E2 and E3 read in the same read transaction (A1 §2): every debt
    /// tuple, the registration it was reported under, `native_map_valid` exactly as stored (`None` when missing or
    /// unreadable), and, for each File row owing only Content or FileTarget, the reserving identity lookup's row count
    /// for its tuple (`None` is lookup pressure).
    pub(crate) fn native_debt_snapshot(
        &self,
        budget: crate::watch::budget::Payload,
        root_bytes: usize,
    ) -> Result<DebtSnapshot> {
        let tx = self.conn.unchecked_transaction()?;
        let debt = {
            let mut stmt = tx.prepare_cached(
                "SELECT identity, volume, file_id, parent_id, kind, roles, reg_volume, root_id, generation
                 FROM native_debt",
            )?;
            let mut rows = stmt.query([])?;
            let mut debt = std::collections::BTreeMap::new();
            while let Some(row) = rows.next()? {
                let bytes = |i| -> Result<Vec<u8>> { Ok(row.get(i)?) };
                let corrupt = || StoreError::Corrupt("invalid native debt tuple".into());
                let kind = match row.get::<_, i64>(4)? {
                    0 => Kind::File,
                    1 => Kind::Dir,
                    _ => Kind::Unknown,
                };
                let identity: String = row.get(0)?;
                debt.insert(
                    identity,
                    (
                        Debt {
                            id: NativeId {
                                volume: bytes(1)?.try_into().map_err(|_| corrupt())?,
                                file_id: bytes(2)?.try_into().map_err(|_| corrupt())?,
                            },
                            parent_id: bytes(3)?.try_into().map_err(|_| corrupt())?,
                            kind,
                            roles: row.get(5)?,
                        },
                        Registration {
                            volume: bytes(6)?.try_into().map_err(|_| corrupt())?,
                            root_id: bytes(7)?.try_into().map_err(|_| corrupt())?,
                            generation: row.get::<_, i64>(8)? as u64,
                        },
                    ),
                );
            }
            debt
        };
        let map_valid = tx.query_row("SELECT value FROM meta WHERE key = ?1", [MAP_VALID], |r| {
            r.get::<_, String>(0)
        });
        // Review 100: the read error that `.ok()` erases (a missing row is the ordinary absence).
        #[cfg(test)]
        if let Err(e) = &map_valid
            && !matches!(e, rusqlite::Error::QueryReturnedNoRows)
        {
            crate::index::absence::diag(|| {
                format!("validity read error (treated as missing): {e:?}")
            });
        }
        let map_valid: Option<String> = map_valid.ok();
        let duties = Role::Content as u8 | Role::FileTarget as u8;
        let mut rows = std::collections::BTreeMap::new();
        for (identity, (row, _)) in &debt {
            if row.kind == Kind::File && row.roles != 0 && row.roles & !duties == 0 {
                let found = native_paths_reserved(&tx, row.id, budget, root_bytes)?.ok_or_else(|| {
                    #[cfg(test)]
                    crate::index::absence::refusal("WatchPayload", "debt_snapshot/reserving-lookup", || {
                        format!(
                            "duty {identity}, reservation {budget:?}, root {root_bytes} bytes, {} lookups before it",
                            rows.len()
                        )
                    });
                    StoreError::WatchPayload
                })?;
                rows.insert(identity.clone(), found.len());
            }
        }
        drop(tx);
        Ok(DebtSnapshot {
            debt,
            map_valid,
            rows,
        })
    }

    /// [native_paths_reserved] on the writer's connection, one statement and so one snapshot.
    pub(crate) fn native_paths_reserved(
        &self,
        id: NativeId,
        budget: crate::watch::budget::Payload,
        root_bytes: usize,
    ) -> Result<Option<Vec<String>>> {
        native_paths_reserved(&self.conn, id, budget, root_bytes)
    }

    /// Whether the committed map is complete (§2.4): an attested native full read set it and nothing invalidated it.
    pub(crate) fn native_map_valid(&self) -> Result<bool> {
        Ok(self.meta(MAP_VALID)?.as_deref() == Some("true"))
    }
}

impl WriteTxn<'_> {
    /// Marks the map complete when every files row carries the identity `witnessed` in this transaction (§2.4); the
    /// caller has established an attested native session whose full walk hashed every admitted file without failure.
    pub(crate) fn validate_native_map(
        &mut self,
        witnessed: &std::collections::BTreeMap<String, NativeId>,
    ) -> Result<()> {
        let result = self.validate_native_map_inner(witnessed);
        self.track(result)
    }

    fn validate_native_map_inner(
        &mut self,
        witnessed: &std::collections::BTreeMap<String, NativeId>,
    ) -> Result<()> {
        let mut stmt = self.conn().prepare_cached("SELECT path FROM files")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if !witnessed.contains_key(
                row.get_ref(0)?
                    .as_str()
                    .map_err(|e| StoreError::Corrupt(e.to_string()))?,
            ) {
                return Ok(());
            }
        }
        drop(rows);
        drop(stmt);
        self.conn()
            .prepare_cached("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, 'true')")?
            .execute([MAP_VALID])?;
        self.map_attested = true;
        Ok(())
    }
}

impl WriteTxn<'_> {
    /// Replaces a file's facts together with the identity witnessed with their bytes.
    pub(crate) fn replace_file_witnessed(&mut self, facts: &FileFacts, id: NativeId) -> Result<()> {
        let result = self
            .replace_file_inner(facts)
            .and_then(|()| self.put_native_id_inner(&facts.file.path, id));
        self.track(result)
    }

    /// Records a witnessed identity for an unchanged committed file; a path without a files row fails the FK.
    pub(crate) fn put_native_id(&mut self, path: &str, id: NativeId) -> Result<()> {
        let result = self.put_native_id_inner(path, id);
        self.track(result)
    }

    /// Forgets the identity of a path whose current bytes could not be read or parsed, since the row no longer
    /// supports its facts; the map is invalidated with it.
    pub(crate) fn forget_native_id(&mut self, path: &str) -> Result<()> {
        let result = self.forget_native_id_inner(path);
        self.track(result)
    }

    fn forget_native_id_inner(&mut self, path: &str) -> Result<()> {
        let removed = self
            .conn()
            .prepare_cached("DELETE FROM native_ids WHERE path = ?1")?
            .execute([path])?;
        if removed > 0 {
            self.invalidate_native_map()?;
        }
        Ok(())
    }

    fn put_native_id_inner(&mut self, path: &str, id: NativeId) -> Result<()> {
        self.conn()
            .prepare_cached(
                "INSERT INTO native_ids (path, volume, file_id) VALUES (?1, ?2, ?3)
                 ON CONFLICT (path) DO UPDATE SET volume = excluded.volume, file_id = excluded.file_id",
            )?
            .execute(params![path, id.volume, id.file_id])?;
        Ok(())
    }

    /// Deletes the validity marker on every unwitnessed replace, since the map may be marked valid again in between.
    pub(crate) fn invalidate_native_map(&mut self) -> Result<()> {
        self.conn()
            .prepare_cached("DELETE FROM meta WHERE key = ?1")?
            .execute([MAP_VALID])?;
        (self.map_invalidated, self.map_attested) = (true, false);
        Ok(())
    }

    /// Registers WATCH paths with their expected native tuples; `false` when the debt collapsed to full recovery.
    /// A compatible tuple merges its role; any other difference collapses WATCH debt as an overflow does.
    pub(crate) fn register_native(
        &mut self,
        entries: &[(String, Registration, Endpoint)],
    ) -> Result<bool> {
        let result = self.register_native_inner(entries);
        self.track(result)
    }

    fn register_native_inner(
        &mut self,
        entries: &[(String, Registration, Endpoint)],
    ) -> Result<bool> {
        if !queue::register(self, entries.iter().map(|(path, ..)| path.as_str()), true)? {
            return Ok(false);
        }
        let conn = self.conn();
        let mut stored = conn.prepare_cached(
            "SELECT reg_volume, root_id, generation, volume, file_id, parent_id, kind FROM native_debt
             WHERE identity = ?1",
        )?;
        let mut merge = conn.prepare_cached(
            "INSERT INTO native_debt VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT (identity) DO UPDATE SET roles = roles | excluded.roles",
        )?;
        for (path, registration, endpoint) in entries {
            let identity = path_identity(path);
            let expected: Tuple = (
                registration.volume.to_vec(),
                registration.root_id.to_vec(),
                registration.generation as i64,
                endpoint.id.volume.to_vec(),
                endpoint.id.file_id.to_vec(),
                endpoint.parent_id.to_vec(),
                endpoint.kind as i64,
            );
            let current: Option<Tuple> = stored
                .query_row([&identity], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                })
                .optional()?;
            if current.is_some_and(|current| current != expected) {
                queue::set_recovery(conn, true)?;
                return Ok(false);
            }
            let (reg_volume, root_id, generation, volume, file_id, parent_id, kind) = expected;
            merge.execute(params![
                identity,
                reg_volume,
                root_id,
                generation,
                volume,
                file_id,
                parent_id,
                kind,
                endpoint.role as i64
            ])?;
        }
        Ok(true)
    }

    /// Sets the stat-health marker to `"true"`, or clears it by deleting its row.
    pub(crate) fn set_stat_pending(&mut self, pending: bool) -> Result<()> {
        #[cfg(test)]
        crate::watch::trace::marker_written();
        let sql = if pending {
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, 'true')"
        } else {
            "DELETE FROM meta WHERE key = ?1"
        };
        let result = self
            .conn()
            .execute(sql, [STAT_PENDING])
            .map(|_| ())
            .map_err(StoreError::from);
        self.track(result)
    }

    /// Commits without a new graph version. A failed step, a replaced or removed file, a set edge or a pre-COMMIT
    /// error yields no outcome and rolls back.
    pub(crate) fn finish_metadata(self) -> Result<MetadataOutcome> {
        self.finish_metadata_with(|_| Ok(()))
    }

    /// [finish_metadata](Self::finish_metadata) with `cut` run on the transaction just before its COMMIT.
    pub(crate) fn finish_metadata_with(
        mut self,
        cut: impl FnOnce(&Connection) -> Result<()>,
    ) -> Result<MetadataOutcome> {
        if self.failed {
            return Err(invalid(
                "a step of this transaction failed; it was rolled back",
            ));
        }
        if !self.touched.is_empty() || self.edges_written {
            return Err(invalid(
                "a metadata-only commit cannot carry fact changes; it was rolled back",
            ));
        }
        if self.versioned_written {
            return Err(invalid(
                "a metadata-only commit cannot write a key versioned with the graph; it was rolled back",
            ));
        }
        let version = read_version(self.conn())?.1;
        cut(self.conn())?;
        self.finish_inner()?;
        Ok(MetadataOutcome { version })
    }
}

/// Clears the stat-health marker inside the caller's transaction; `true` when it was set.
pub(crate) fn clear_stat_pending(conn: &Connection) -> Result<bool> {
    let cleared = conn.execute("DELETE FROM meta WHERE key = ?1", [STAT_PENDING])? != 0;
    #[cfg(test)]
    if cleared {
        crate::watch::trace::marker_written();
    }
    Ok(cleared)
}
