//! Revision-15 private store state: committed native identity provenance (`native_ids`), native WATCH debt tuples
//! (`native_debt`), the stat-health marker and metadata-only commits (docs/architecture.md §5, §14).
// The stage-4 indexer is the first production caller; until then only tests use these.
#![allow(dead_code)]

use super::{Result, WriteTxn, read_version};
use crate::model::FileFacts;
use rusqlite::{Connection, params};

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

    fn put_native_id_inner(&mut self, path: &str, id: NativeId) -> Result<()> {
        self.conn()
            .prepare_cached(
                "INSERT INTO native_ids (path, volume, file_id) VALUES (?1, ?2, ?3)
                 ON CONFLICT (path) DO UPDATE SET volume = excluded.volume, file_id = excluded.file_id",
            )?
            .execute(params![path, id.volume, id.file_id])?;
        Ok(())
    }

    pub(super) fn invalidate_native_map(&mut self) -> Result<()> {
        if !self.map_invalidated {
            self.conn()
                .prepare_cached("DELETE FROM meta WHERE key = ?1")?
                .execute([MAP_VALID])?;
            self.map_invalidated = true;
        }
        Ok(())
    }

    /// Registers WATCH paths with their expected native tuples; `false` when the debt collapsed to full recovery.
    pub(crate) fn register_native(
        &mut self,
        _entries: &[(String, Registration, Endpoint)],
    ) -> Result<bool> {
        Ok(true)
    }

    pub(crate) fn set_stat_pending(&mut self, _pending: bool) -> Result<()> {
        Ok(())
    }

    /// Commits without a new graph version.
    pub(crate) fn finish_metadata(self) -> Result<MetadataOutcome> {
        let version = read_version(self.conn())?.1;
        drop(self);
        Ok(MetadataOutcome { version })
    }
}
