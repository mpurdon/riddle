//! The index of attachments fetched to disk (`docs/DAILY_DRIVER_PLAN.md`
//! §4). A row says where one part's bytes are and when they were last
//! opened; `App::fetch_attachment` writes the file and the row together and
//! maintenance evicts oldest-opened first to a size cap. The original
//! filename is kept here for display while the file on disk carries a
//! sanitised one.

use crate::{now_ts, Store};
use riddle_core::MessageId;
use riddle_errors::Result;
use rusqlite::{params, OptionalExtension};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedAttachment {
    pub message_id: MessageId,
    pub attachment_id: String,
    pub filename: String,
    pub mime_type: String,
    pub path: String,
    pub size_bytes: u64,
    pub fetched_at: i64,
    pub last_opened_at: i64,
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<CachedAttachment> {
    Ok(CachedAttachment {
        message_id: MessageId(r.get("message_id")?),
        attachment_id: r.get("attachment_id")?,
        filename: r.get("filename")?,
        mime_type: r.get("mime_type")?,
        path: r.get("path")?,
        size_bytes: r.get::<_, i64>("size_bytes")? as u64,
        fetched_at: r.get("fetched_at")?,
        last_opened_at: r.get("last_opened_at")?,
    })
}

const COLS: &str =
    "message_id, attachment_id, filename, mime_type, path, size_bytes, fetched_at, last_opened_at";

pub fn get(
    store: &Store,
    message_id: &MessageId,
    attachment_id: &str,
) -> Result<Option<CachedAttachment>> {
    store.read(|c| {
        c.query_row(
            &format!(
                "SELECT {COLS} FROM attachment_cache WHERE message_id = ?1 AND attachment_id = ?2"
            ),
            params![message_id.as_str(), attachment_id],
            row,
        )
        .optional()
    })
}

pub fn put(store: &Store, a: &CachedAttachment) -> Result<()> {
    store.write(|c| {
        c.execute(
            &format!("INSERT OR REPLACE INTO attachment_cache ({COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"),
            params![
                a.message_id.as_str(),
                a.attachment_id,
                a.filename,
                a.mime_type,
                a.path,
                a.size_bytes as i64,
                a.fetched_at,
                a.last_opened_at
            ],
        )?;
        Ok(())
    })
}

/// Note an open, so eviction keeps what is used.
pub fn touch(store: &Store, message_id: &MessageId, attachment_id: &str) -> Result<()> {
    store.write(|c| {
        c.execute(
            "UPDATE attachment_cache SET last_opened_at = ?3 WHERE message_id = ?1 AND attachment_id = ?2",
            params![message_id.as_str(), attachment_id, now_ts()],
        )?;
        Ok(())
    })
}

pub fn remove(store: &Store, message_id: &MessageId, attachment_id: &str) -> Result<()> {
    store.write(|c| {
        c.execute(
            "DELETE FROM attachment_cache WHERE message_id = ?1 AND attachment_id = ?2",
            params![message_id.as_str(), attachment_id],
        )?;
        Ok(())
    })
}

/// Every row, least recently opened first: the order eviction walks.
pub fn all_by_last_opened(store: &Store) -> Result<Vec<CachedAttachment>> {
    store.read(|c| {
        let mut st = c.prepare(&format!(
            "SELECT {COLS} FROM attachment_cache ORDER BY last_opened_at ASC, fetched_at ASC"
        ))?;
        let rows = st.query_map([], row)?;
        rows.collect()
    })
}

pub fn total_bytes(store: &Store) -> Result<u64> {
    store.read(|c| {
        c.query_row(
            "SELECT COALESCE(SUM(size_bytes), 0) FROM attachment_cache",
            [],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n.max(0) as u64)
    })
}
