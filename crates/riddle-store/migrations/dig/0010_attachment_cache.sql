-- Attachments fetched from the provider and kept on disk under the cache
-- directory, so the second open reads no provider and Quick Look, Save and
-- inline images all serve from one copy. `last_opened_at` orders eviction
-- to the size cap; the row is the index, the file is the content.
CREATE TABLE attachment_cache (
  message_id TEXT NOT NULL,
  attachment_id TEXT NOT NULL,
  filename TEXT NOT NULL,
  mime_type TEXT NOT NULL,
  path TEXT NOT NULL,
  size_bytes INTEGER NOT NULL,
  fetched_at INTEGER NOT NULL,
  last_opened_at INTEGER NOT NULL,
  PRIMARY KEY (message_id, attachment_id)
);
CREATE INDEX attachment_cache_opened ON attachment_cache(last_opened_at);
