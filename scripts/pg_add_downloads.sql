-- Downloads part 2 (2026-12-18). The server applies this itself at start
-- (rust/server/src/dl/mod.rs SCHEMA); kept here for manual use.
ALTER TABLE media_items ADD COLUMN IF NOT EXISTS download_who TEXT NOT NULL DEFAULT 'everyone';
CREATE TABLE IF NOT EXISTS media_crc32 (
  media_id BIGINT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
  size BIGINT NOT NULL,
  crc BIGINT NOT NULL,
  PRIMARY KEY (media_id, size)
);
CREATE TABLE IF NOT EXISTS offline_queue (
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  media_id BIGINT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
  quality TEXT NOT NULL DEFAULT 'auto',
  from_device TEXT,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, media_id)
);
