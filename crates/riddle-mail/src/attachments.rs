//! Files on the way out (`docs/DAILY_DRIVER_PLAN.md` §6): where a draft's
//! local attachments live, how a forwarded one is fetched at send time, and
//! the limit every add is checked against.
//!
//! A local file's bytes are copied under `dataDir/drafts/<draftId>/<id>` the
//! moment it is attached, so the draft survives the file being moved or the
//! Mac restarting; a forwarded attachment is a reference (`message_id`,
//! `attachment_id`) resolved through the received-attachment cache when the
//! message is sent, never copied twice. This crate cannot see that cache
//! (it lives in `riddle-app`), so `AttachmentSource` is a trait the
//! integrator registers in `Services`; the registry-backed implementation
//! here is what the fixture tests use.
//!
//! Paths are content: the directory layout uses ids, the log lines carry
//! ids and byte counts, and a file's name is stored on the draft row.

use crate::provider::{OutgoingAttachment, MAX_ATTACHMENT_BYTES};
use crate::registry::ProviderRegistry;
use async_trait::async_trait;
use riddle_core::{Dig, Draft, DraftAttachment, DraftAttachmentSource, MessageId};
use riddle_errors::{Result, RiddleError};
use riddle_observability::{rinfo, rwarn, Category};
use riddle_store::{repo, Stores};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Where the bytes of a `Forwarded` attachment come from at send time.
#[async_trait]
pub trait AttachmentSource: Send + Sync {
    async fn bytes(
        &self,
        dig: &Dig,
        message_id: &MessageId,
        attachment_id: &str,
    ) -> Result<Vec<u8>>;
}

/// Sized handle for `Services::insert`.
pub struct AttachmentSourceHandle(pub Arc<dyn AttachmentSource>);

/// Fetches straight from the provider through the registry, with no cache:
/// enough for the fixture provider and for a CLI run. The app registers a
/// source over its received-attachment cache instead.
pub struct RegistryAttachmentSource {
    pub stores: Arc<Stores>,
    pub registry: Arc<ProviderRegistry>,
}

#[async_trait]
impl AttachmentSource for RegistryAttachmentSource {
    async fn bytes(
        &self,
        dig: &Dig,
        message_id: &MessageId,
        attachment_id: &str,
    ) -> Result<Vec<u8>> {
        let store = self.stores.dig(&dig.id)?;
        let m = repo::messages::get(&store, &dig.id, message_id)?
            .ok_or_else(|| RiddleError::not_found(format!("message {message_id}")))?;
        self.registry
            .provider_for(dig)?
            .get_attachment(&m.provider_id, attachment_id)
            .await
    }
}

/// The draft attachment store: one directory per draft under the data
/// directory (a temporary directory for an in-memory app).
pub struct DraftFiles {
    root: PathBuf,
}

impl DraftFiles {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// A fresh directory under the system temp dir, for in-memory apps and
    /// tests.
    pub fn temp() -> Self {
        Self::new(
            std::env::temp_dir().join(format!("riddle-drafts-{}", uuid::Uuid::new_v4().simple())),
        )
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn dir(&self, draft_id: &str) -> PathBuf {
        self.root.join(safe_segment(draft_id))
    }

    /// Where one attachment's bytes live.
    pub fn path(&self, draft_id: &str, attachment_id: &str) -> PathBuf {
        self.dir(draft_id).join(safe_segment(attachment_id))
    }

    /// Copy a local file in. Returns the byte count.
    pub fn store_file(&self, draft_id: &str, attachment_id: &str, from: &Path) -> Result<u64> {
        let dir = self.dir(draft_id);
        std::fs::create_dir_all(&dir)
            .map_err(|e| RiddleError::store(format!("draft files directory: {e}")))?;
        let to = self.path(draft_id, attachment_id);
        let n = std::fs::copy(from, &to)
            .map_err(|e| RiddleError::store(format!("draft attachment copy: {e}")))?;
        rinfo!(
            Category::Actions,
            "draft {} attachment {} stored: {} bytes",
            draft_id,
            attachment_id,
            n
        );
        Ok(n)
    }

    pub fn read(&self, draft_id: &str, attachment_id: &str) -> Result<Vec<u8>> {
        std::fs::read(self.path(draft_id, attachment_id)).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                RiddleError::not_found(format!(
                    "the file of attachment {attachment_id} is no longer in the draft store"
                ))
            } else {
                RiddleError::store(format!("draft attachment read: {e}"))
            }
        })
    }

    /// Delete a draft's directory; nothing to do when it never had files.
    pub fn remove_draft(&self, draft_id: &str) -> Result<()> {
        let dir = self.dir(draft_id);
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => {
                rinfo!(Category::Actions, "draft {} files removed", draft_id);
                Ok(())
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(RiddleError::store(format!("draft files remove: {e}"))),
        }
    }

    /// Delete every draft directory whose id is not in `live`, for boot:
    /// a crash between removing the row and the files leaves a directory
    /// behind. Returns how many went.
    pub fn sweep(&self, live: &HashSet<String>) -> Result<usize> {
        let entries = match std::fs::read_dir(&self.root) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(RiddleError::store(format!("draft files list: {e}"))),
        };
        let mut removed = 0;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if live.contains(&name) {
                continue;
            }
            match std::fs::remove_dir_all(entry.path()) {
                Ok(()) => removed += 1,
                Err(e) => rwarn!(
                    Category::Actions,
                    "orphan draft directory {} not removed: {e}",
                    name
                ),
            }
        }
        if removed > 0 {
            rinfo!(
                Category::Actions,
                "removed {} orphan draft directories",
                removed
            );
        }
        Ok(removed)
    }
}

/// An id as a path segment: ids are UUIDs, but nothing here trusts that.
fn safe_segment(id: &str) -> String {
    let s: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if s.is_empty() {
        "_".into()
    } else {
        s
    }
}

/// Bytes as the person reads them: "31 MB", "812 KB".
pub fn human_bytes(n: u64) -> String {
    const MB: u64 = 1024 * 1024;
    const KB: u64 = 1024;
    if n >= MB {
        let mb = n as f64 / MB as f64;
        if mb >= 10.0 {
            format!("{} MB", mb.round() as u64)
        } else {
            format!("{mb:.1} MB")
        }
    } else if n >= KB {
        format!("{} KB", n.div_ceil(KB))
    } else {
        format!("{n} B")
    }
}

/// The draft's attachments in bytes.
pub fn total_bytes(draft: &Draft) -> u64 {
    draft.attachments.iter().map(|a| a.size_bytes).sum()
}

/// Refuse when the draft's attachments plus `adding` would pass Gmail's
/// limit, with the reason the composer shows under the Send control.
pub fn check_total(draft: &Draft, adding: u64) -> Result<()> {
    let total = total_bytes(draft) + adding;
    if total > MAX_ATTACHMENT_BYTES {
        return Err(RiddleError::invalid(format!(
            "Attachments total {}; Gmail's limit is {}",
            human_bytes(total),
            human_bytes(MAX_ATTACHMENT_BYTES)
        )));
    }
    Ok(())
}

/// A media type from the extension, for a local file attached without one
/// named. Deliberately short: the provider and the reader both sniff.
pub fn guess_mime(filename: &str) -> &'static str {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "svg" => "image/svg+xml",
        "txt" | "md" | "log" => "text/plain",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "zip" => "application/zip",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "ics" => "text/calendar",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "pages" | "numbers" | "key" => "application/zip",
        _ => "application/octet-stream",
    }
}

/// Resolve every attachment's bytes: `Local` from the draft files,
/// `Forwarded` through the source. A forwarded part the provider no
/// longer has fails the send as `not_found` rather than going out short.
pub async fn resolve(
    files: &DraftFiles,
    source: Option<&dyn AttachmentSource>,
    dig: &Dig,
    draft: &Draft,
) -> Result<Vec<OutgoingAttachment>> {
    let mut out = Vec::with_capacity(draft.attachments.len());
    for a in &draft.attachments {
        let bytes = match &a.source {
            DraftAttachmentSource::Local { .. } => files.read(&draft.id, &a.id)?,
            DraftAttachmentSource::Forwarded {
                message_id,
                attachment_id,
            } => {
                let source = source.ok_or_else(|| {
                    RiddleError::internal("no attachment source registered for forwarded files")
                })?;
                source.bytes(dig, message_id, attachment_id).await?
            }
        };
        out.push(OutgoingAttachment {
            filename: a.filename.clone(),
            mime_type: a.mime_type.clone(),
            bytes,
            inline_cid: a.inline_cid.clone(),
        });
    }
    Ok(out)
}

/// The attachment of a draft by id.
pub fn find<'a>(draft: &'a Draft, attachment_id: &str) -> Option<&'a DraftAttachment> {
    draft.attachments.iter().find(|a| a.id == attachment_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_people_say_them_and_the_limit_names_both_numbers() {
        assert_eq!(human_bytes(500), "500 B");
        assert_eq!(human_bytes(1500), "2 KB");
        assert_eq!(human_bytes(3 * 1024 * 1024 + 200_000), "3.2 MB");
        assert_eq!(human_bytes(31 * 1024 * 1024), "31 MB");
        let draft = Draft {
            attachments: vec![DraftAttachment {
                id: "a".into(),
                filename: "big.zip".into(),
                mime_type: "application/zip".into(),
                size_bytes: 20 * 1024 * 1024,
                inline_cid: None,
                source: DraftAttachmentSource::Local { path: "x".into() },
            }],
            ..Default::default()
        };
        let err = check_total(&draft, 11 * 1024 * 1024).unwrap_err();
        assert_eq!(err.kind, riddle_errors::ErrorKind::Invalid);
        assert_eq!(
            err.message,
            "Attachments total 31 MB; Gmail's limit is 25 MB"
        );
        assert!(check_total(&draft, 5 * 1024 * 1024).is_ok());
    }

    #[test]
    fn files_are_stored_under_the_draft_removed_with_it_and_orphans_swept() {
        let files = DraftFiles::temp();
        let src = files.root().join("src.txt");
        std::fs::create_dir_all(files.root()).unwrap();
        std::fs::write(&src, b"hello").unwrap();
        assert_eq!(files.store_file("d1", "a1", &src).unwrap(), 5);
        assert_eq!(files.read("d1", "a1").unwrap(), b"hello");
        files.store_file("d2", "a2", &src).unwrap();
        std::fs::remove_file(&src).unwrap();
        let live: HashSet<String> = ["d1".to_string()].into_iter().collect();
        assert_eq!(files.sweep(&live).unwrap(), 1);
        assert!(files.read("d2", "a2").is_err());
        assert!(files.read("d1", "a1").is_ok());
        files.remove_draft("d1").unwrap();
        assert_eq!(
            files.read("d1", "a1").unwrap_err().kind,
            riddle_errors::ErrorKind::NotFound
        );
        files.remove_draft("never").unwrap();
        let _ = std::fs::remove_dir_all(files.root());
    }

    #[test]
    fn the_media_type_comes_from_the_extension_with_a_safe_default() {
        assert_eq!(guess_mime("Q3.PDF"), "application/pdf");
        assert_eq!(guess_mime("photo.jpeg"), "image/jpeg");
        assert_eq!(guess_mime("noext"), "application/octet-stream");
    }
}
