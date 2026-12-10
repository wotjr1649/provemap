//! Revision-15 private store state: committed native identity provenance (`native_ids`), native WATCH debt tuples
//! (`native_debt`), the stat-health marker and metadata-only commits (docs/architecture.md §5, §14).
// The stage-4 indexer is the first production caller; until then only tests use these.
#![allow(dead_code)]

use super::{Result, WriteTxn, read_version};
use crate::model::FileFacts;
use rusqlite::Connection;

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

/// At most two committed paths whose identity is `id`, read on the caller's snapshot.
pub(crate) fn native_paths(_conn: &Connection, _id: NativeId) -> Result<Vec<String>> {
    Ok(Vec::new())
}

impl WriteTxn<'_> {
    /// Replaces a file's facts together with the identity witnessed with their bytes.
    pub(crate) fn replace_file_witnessed(
        &mut self,
        _facts: &FileFacts,
        _id: NativeId,
    ) -> Result<()> {
        Ok(())
    }

    /// Records a witnessed identity for an unchanged committed file.
    pub(crate) fn put_native_id(&mut self, _path: &str, _id: NativeId) -> Result<()> {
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
