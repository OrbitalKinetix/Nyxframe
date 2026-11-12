-- Playlist imports, round 2 (2026-11-12). Idempotent.
--
-- archived_at        removed playlists are kept (their URL, settings and
--                    which videos were already done) and can be restored
-- check_every_minutes how often the playlist is listed again (default hourly)
-- source_kind        'playlist' or 'channel' (a channel's uploads)
-- min/max_seconds, skip_shorts, include_words, exclude_words: filters
-- title_remove       phrases taken out of every imported title
-- add_to_collection / collection_id: posts also go in a collection
-- notify_owner       notifications for the importer (posted / failed)
-- items.duration / items.priority: for filters and "move to front"

ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS archived_at TIMESTAMP;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS check_every_minutes INT NOT NULL DEFAULT 60;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS source_kind TEXT NOT NULL DEFAULT 'playlist';
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS min_seconds INT;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS max_seconds INT;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS skip_shorts BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS include_words JSONB NOT NULL DEFAULT '[]';
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS exclude_words JSONB NOT NULL DEFAULT '[]';
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS title_remove JSONB NOT NULL DEFAULT '[]';
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS add_to_collection BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS collection_id BIGINT REFERENCES media_collections(id) ON DELETE SET NULL;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS notify_owner BOOLEAN NOT NULL DEFAULT true;
ALTER TABLE playlist_import_items ADD COLUMN IF NOT EXISTS duration DOUBLE PRECISION;
ALTER TABLE playlist_import_items ADD COLUMN IF NOT EXISTS priority INT NOT NULL DEFAULT 0;

ALTER TABLE playlist_imports DROP CONSTRAINT IF EXISTS playlist_imports_check_every;
ALTER TABLE playlist_imports ADD CONSTRAINT playlist_imports_check_every CHECK (check_every_minutes BETWEEN 15 AND 1440);
ALTER TABLE playlist_imports DROP CONSTRAINT IF EXISTS playlist_imports_source_kind;
ALTER TABLE playlist_imports ADD CONSTRAINT playlist_imports_source_kind CHECK (source_kind IN ('playlist', 'channel'));

CREATE INDEX IF NOT EXISTS idx_playlist_imports_due ON playlist_imports(last_checked_at) WHERE enabled AND archived_at IS NULL;
