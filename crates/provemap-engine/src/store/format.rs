use super::{Result, StoreError, components_text, db_path, new_epoch};
use rusqlite::{Connection, ErrorCode, OpenFlags};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

const LABEL: &str = "store-format";
const MAGIC: &str = "provemap-store-format-v1\n";
const MAX_LABEL: u64 = 4096;
pub(super) const RESET_MARK: &str = "graph.db.reset";

pub(super) struct Admission {
    pub labelled: bool,
    pub database: bool,
    pub reset: bool,
    pub shared_wal: bool,
}

fn incompatible(reason: &'static str) -> StoreError {
    StoreError::Incompatible(reason)
}

pub(super) fn regular(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && crate::discover::refusal_of(&meta).is_none() => Ok(true),
        Ok(_) => Err(incompatible("a store artifact is not a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn label_bytes() -> Result<String> {
    let contents = format!("{MAGIC}{}", components_text());
    if contents.len() as u64 > MAX_LABEL {
        return Err(incompatible("compiled format label exceeds its size limit"));
    }
    Ok(contents)
}

pub(super) fn admit(dir: &Path) -> Result<Admission> {
    let label = dir.join(LABEL);
    let labelled = regular(&label)?;
    if labelled {
        let mut bytes = Vec::new();
        File::open(&label)?
            .take(MAX_LABEL + 1)
            .read_to_end(&mut bytes)?;
        if bytes != label_bytes()?.as_bytes() {
            return Err(incompatible("unrecognized store-format label"));
        }
    }
    let database = regular(&db_path(dir))?;
    let wal = regular(&dir.join("graph.db-wal"))?;
    let shm = regular(&dir.join("graph.db-shm"))?;
    let reset = regular(&dir.join(RESET_MARK))?;
    if !labelled && (database || wal || shm || reset) {
        return Err(incompatible("unlabelled store artifacts"));
    }
    Ok(Admission {
        labelled,
        database,
        reset,
        shared_wal: wal && shm,
    })
}

/// The schema b-tree root is page one. Use its empty leaf header only to select an SQLite probe
/// that does not create shared sidecars; SQLite still decides whether the schema is initialized.
pub(super) fn possibly_pre_meta(dir: &Path) -> Result<bool> {
    let mut file = File::open(db_path(dir))?;
    if file.metadata()?.len() == 0 {
        return Ok(true);
    }
    let mut header = [0; 105];
    match file.read_exact(&mut header) {
        Ok(()) => Ok(header.starts_with(b"SQLite format 3\0")
            && header[100] == 0x0d
            && header[103..105] == [0, 0]),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Consult SQLite without creating sidecars for a store that may still have no metadata.
pub(super) fn probe_pre_meta(dir: &Path) -> Result<bool> {
    let wal = match fs::symlink_metadata(dir.join("graph.db-wal")) {
        Ok(meta) if meta.is_file() && crate::discover::refusal_of(&meta).is_none() => {
            meta.len() != 0
        }
        Ok(_) => return Err(incompatible("a store artifact is not a regular file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    let probe = if wal {
        // Read an existing WAL through SQLite's private WAL index.
        let conn = super::open_database(dir, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        conn
    } else {
        // SQLite cannot open an absent WAL in read-only exclusive mode. No WAL state is applicable.
        let file = db_path(dir);
        let name = file
            .to_str()
            .ok_or_else(|| rusqlite::Error::InvalidPath(file.clone()))?;
        let name = name
            .replace('%', "%25")
            .replace('?', "%3f")
            .replace('#', "%23");
        Connection::open_with_flags(
            format!("file:{name}?immutable=1"),
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?
    };
    Ok(!initialized(&probe)?)
}

pub(super) fn publish(dir: &Path) -> Result<()> {
    let contents = label_bytes()?;
    let temp = dir.join(format!("{LABEL}.{}.tmp", new_epoch()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = (|| -> Result<()> {
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        drop(file);
        // A hard link makes the completed bytes visible atomically and refuses to replace any existing name.
        fs::hard_link(&temp, dir.join(LABEL))?;
        Ok(())
    })();
    let cleanup = fs::remove_file(temp);
    result?;
    cleanup?;
    Ok(())
}

/// Validates readable components before quick-check or reset. A database with no schema can be initialized.
pub(super) fn initialized(conn: &Connection) -> Result<bool> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'meta')",
        [],
        |row| row.get(0),
    )?;
    if exists {
        let components = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM meta WHERE key = 'components' AND typeof(value) = 'text' AND value = ?1)",
            [components_text()],
            |row| row.get::<_, bool>(0),
        );
        if matches!(&components, Err(error) if error.sqlite_error_code() == Some(ErrorCode::Unknown))
        {
            let columns: i64 = conn.query_row(
                "SELECT count(*) FROM pragma_table_info('meta') WHERE lower(name) IN ('key', 'value')",
                [],
                |row| row.get(0),
            )?;
            if columns != 2 {
                return Err(incompatible("database meta table has no component fields"));
            }
        }
        let matches = components?;
        if !matches {
            return Err(incompatible(
                "database components disagree with the format label",
            ));
        }
    } else if conn.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_schema)", [], |row| {
        row.get::<_, bool>(0)
    })? {
        return Err(incompatible("database schema has no component metadata"));
    }
    Ok(exists)
}
