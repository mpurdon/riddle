//! Received attachments (`docs/DAILY_DRIVER_PLAN.md` §4): fetched from the
//! provider once, kept under the cache directory, indexed in the Dig
//! store's `attachment_cache`, and served from there to Open, Quick Look,
//! Save and the inline images of a message body. Reading is not a mutation,
//! so these are read services, not Actions, and Activity does not record an
//! open: that would be a log of what the person read.
//!
//! Inline images go to the webview as `data:` URIs rather than through a
//! custom URI scheme: the body renders in a sandboxed `srcdoc` iframe whose
//! policy already allows `data:` images, and a scheme would have to be let
//! through that sandbox and the content-security policy both. An inline
//! part that is not an image (HTML, text) is served as `text/plain`, so a
//! body can never pull a second document into itself.
//!
//! Filenames are content: the file on disk carries a sanitised name and the
//! log lines carry ids and byte counts only.

use crate::App;
use async_trait::async_trait;
use base64::Engine;
use riddle_core::*;
use riddle_errors::{Result, RiddleError};
use riddle_mail::AttachmentSource;
use riddle_observability::{rinfo, rwarn, Category};
use riddle_store::repo;
use riddle_store::repo::attachment_cache::CachedAttachment;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Weak;

/// The bytes of a forwarded draft attachment, through the cache: fetched
/// from the provider once however many times the draft is mirrored and
/// then sent (`DAILY_DRIVER_PLAN` §6).
pub struct CachedAttachmentSource(pub Weak<App>);

#[async_trait]
impl AttachmentSource for CachedAttachmentSource {
    async fn bytes(
        &self,
        dig: &Dig,
        message_id: &MessageId,
        attachment_id: &str,
    ) -> Result<Vec<u8>> {
        let app = self
            .0
            .upgrade()
            .ok_or_else(|| RiddleError::internal("app has gone away"))?;
        let fetched = app
            .fetch_attachment(&dig.id, message_id, attachment_id)
            .await?;
        std::fs::read(&fetched.path)
            .map_err(|e| RiddleError::store(format!("attachment cache read: {e}")))
    }
}

/// The cache stays under this many bytes after maintenance (2 GB).
pub const CACHE_CAP_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// An inline part larger than this is left out of the body rather than
/// embedded (a `data:` URI of it would be as large again).
pub const INLINE_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// A filename safe to write under the cache: no path separators, no leading
/// dot, no control characters, at most 120 characters, never empty.
pub fn safe_filename(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '\0' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect::<String>()
        .trim()
        .trim_start_matches('.')
        .to_string();
    if out.len() > 120 {
        // Keep the extension when there is one.
        let ext = Path::new(&out)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        let keep = 120usize.saturating_sub(ext.len());
        let stem: String = out.chars().take(keep).collect();
        out = format!("{stem}{ext}");
    }
    if out.is_empty() {
        "attachment".into()
    } else {
        out
    }
}

/// The type an inline part is served as: images as themselves, anything
/// else (an HTML part, text, a script someone named `.png` in a header)
/// as plain text.
pub fn inline_mime(mime: &str) -> &str {
    if mime.starts_with("image/") {
        mime
    } else {
        "text/plain"
    }
}

impl App {
    /// Boot: delete draft directories with no draft row (a crash between
    /// removing the row and the files). Bookkeeping: a failure is logged.
    pub fn sweep_draft_files(&self, files: &riddle_mail::DraftFiles) {
        let live = self.list_digs().and_then(|digs| {
            let mut ids = HashSet::new();
            for d in digs {
                let store = self.stores.dig(&d.id)?;
                ids.extend(repo::drafts::list(&store)?.into_iter().map(|d| d.id));
            }
            Ok(ids)
        });
        match live.and_then(|ids| files.sweep(&ids)) {
            Ok(_) => {}
            Err(e) => rwarn!(Category::App, "draft files not swept: {}", e.kind.as_str()),
        }
    }

    /// The directory fetched attachments live in.
    pub fn attachment_cache_dir(&self) -> PathBuf {
        match &self.config.cache_dir {
            Some(c) => c.join("attachments"),
            None => std::env::temp_dir()
                .join(format!("riddle-cache-{}", self.config.build.profile))
                .join("attachments"),
        }
    }

    fn attachment_meta(&self, m: &Message, attachment_id: &str) -> Result<AttachmentMeta> {
        m.attachments
            .iter()
            .find(|a| a.provider_id.as_deref() == Some(attachment_id))
            .cloned()
            .ok_or_else(|| RiddleError::not_found(format!("attachment {attachment_id}")))
    }

    /// The bytes of one attachment from the cache, fetching from the
    /// provider on a miss, and where they now are.
    pub async fn fetch_attachment(
        &self,
        dig_id: &DigId,
        message_id: &MessageId,
        attachment_id: &str,
    ) -> Result<FetchedAttachment> {
        let store = self.stores.dig(dig_id)?;
        let m = repo::messages::get(&store, dig_id, message_id)?
            .ok_or_else(|| RiddleError::not_found(format!("message {message_id}")))?;
        let meta = self.attachment_meta(&m, attachment_id)?;
        if let Some(row) = repo::attachment_cache::get(&store, message_id, attachment_id)? {
            if Path::new(&row.path).is_file() {
                repo::attachment_cache::touch(&store, message_id, attachment_id)?;
                return Ok(FetchedAttachment {
                    message_id: message_id.clone(),
                    attachment_id: attachment_id.into(),
                    filename: row.filename,
                    mime_type: row.mime_type,
                    size_bytes: row.size_bytes,
                    path: row.path,
                    cached: true,
                });
            }
            // The file went (a cleared cache); the row is stale.
            repo::attachment_cache::remove(&store, message_id, attachment_id)?;
        }
        let dig = self.dig(dig_id)?;
        let domains = self.services.require::<crate::domains::Domains>()?;
        let provider = domains.providers.provider_for(&dig)?;
        let bytes = provider
            .get_attachment(&m.provider_id, attachment_id)
            .await?;
        let dir = self
            .attachment_cache_dir()
            .join(dig_id.as_str())
            .join(message_id.provider_id())
            .join(safe_filename(attachment_id));
        std::fs::create_dir_all(&dir)
            .map_err(|e| RiddleError::store(format!("attachment cache directory: {e}")))?;
        let path = dir.join(safe_filename(&meta.filename));
        std::fs::write(&path, &bytes)
            .map_err(|e| RiddleError::store(format!("attachment cache write: {e}")))?;
        let now = riddle_store::now_ts();
        let row = CachedAttachment {
            message_id: message_id.clone(),
            attachment_id: attachment_id.into(),
            filename: meta.filename.clone(),
            mime_type: meta.mime_type.clone(),
            path: path.to_string_lossy().into_owned(),
            size_bytes: bytes.len() as u64,
            fetched_at: now,
            last_opened_at: now,
        };
        repo::attachment_cache::put(&store, &row)?;
        rinfo!(
            Category::Sync,
            "attachment {} of {} fetched to the cache: {} bytes",
            attachment_id,
            message_id,
            bytes.len()
        );
        Ok(FetchedAttachment {
            message_id: message_id.clone(),
            attachment_id: attachment_id.into(),
            filename: meta.filename,
            mime_type: meta.mime_type,
            size_bytes: row.size_bytes,
            path: row.path,
            cached: false,
        })
    }

    /// Every inline part of a message as `content id → data URI`, for the
    /// body's `cid:` references. Parts that are not images are served as
    /// text; parts over `INLINE_MAX_BYTES` and parts the provider no longer
    /// has are left out, and the body shows its `alt` text for them.
    pub async fn inline_images(
        &self,
        dig_id: &DigId,
        message_id: &MessageId,
    ) -> Result<BTreeMap<String, String>> {
        let store = self.stores.dig(dig_id)?;
        let m = repo::messages::get(&store, dig_id, message_id)?
            .ok_or_else(|| RiddleError::not_found(format!("message {message_id}")))?;
        let mut out = BTreeMap::new();
        for a in m.attachments.iter() {
            let (Some(cid), Some(aid)) = (&a.content_id, &a.provider_id) else {
                continue;
            };
            if a.size_bytes > INLINE_MAX_BYTES {
                continue;
            }
            let fetched = match self.fetch_attachment(dig_id, message_id, aid).await {
                Ok(f) => f,
                Err(e) if e.kind == riddle_errors::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let bytes = std::fs::read(&fetched.path)
                .map_err(|e| RiddleError::store(format!("attachment cache read: {e}")))?;
            let mime = inline_mime(&fetched.mime_type);
            let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
            out.insert(cid.clone(), format!("data:{mime};base64,{data}"));
        }
        Ok(out)
    }

    /// Evict least recently opened attachments until the cache is under
    /// `cap`; returns how many were removed. Maintenance calls it.
    pub fn evict_attachment_cache(&self, cap: u64) -> Result<usize> {
        let mut removed = 0;
        for (dig_id, store) in self.stores.open_digs() {
            let mut total = repo::attachment_cache::total_bytes(&store)?;
            if total <= cap {
                continue;
            }
            for row in repo::attachment_cache::all_by_last_opened(&store)? {
                if total <= cap {
                    break;
                }
                if let Err(e) = std::fs::remove_file(&row.path) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        rwarn!(
                            Category::App,
                            "attachment {} of {} not evicted: {e}",
                            row.attachment_id,
                            row.message_id
                        );
                        continue;
                    }
                }
                repo::attachment_cache::remove(&store, &row.message_id, &row.attachment_id)?;
                total = total.saturating_sub(row.size_bytes);
                removed += 1;
            }
            rinfo!(
                Category::App,
                "attachment cache of {} evicted to {} bytes",
                dig_id,
                total
            );
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filename_with_path_separators_a_leading_dot_or_no_name_is_made_safe() {
        assert_eq!(safe_filename("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_filename(".hidden"), "hidden");
        assert_eq!(safe_filename("  "), "attachment");
        assert_eq!(safe_filename("a\u{0}b.pdf"), "a_b.pdf");
        let long = format!("{}.pdf", "x".repeat(300));
        let safe = safe_filename(&long);
        assert!(safe.len() <= 120 && safe.ends_with(".pdf"));
    }

    #[test]
    fn an_inline_image_keeps_its_type_and_any_other_inline_part_is_text() {
        assert_eq!(inline_mime("image/png"), "image/png");
        assert_eq!(inline_mime("image/svg+xml"), "image/svg+xml");
        assert_eq!(inline_mime("text/html"), "text/plain");
        assert_eq!(inline_mime("application/pdf"), "text/plain");
    }
}
