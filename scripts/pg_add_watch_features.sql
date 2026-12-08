-- 2026-12-07 watching + browsing features (server src/watch/): profiles,
-- play queue, watched marks, timestamp notes, hide & mute, per-creator
-- player choices, audio analysis (loudness, silences, fingerprints), skip
-- segments (intro / recap / credits), SponsorBlock cache, auto chapters,
-- series, premieres, translated captions, pinned saved searches, a video
-- length column and a trigram index for instant search.
--
-- Profile-scoped rows carry profile_id: 0 is the account's main profile,
-- any other value is a user_profiles.id of the same account.
--
-- Idempotent: safe to re-run. Apply right before deploying the server that
-- uses it (media_watch_progress gets a new primary key).

CREATE EXTENSION IF NOT EXISTS pg_trgm;

-- ---- profiles ---------------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS user_profiles (
  id BIGSERIAL PRIMARY KEY,
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  color TEXT NOT NULL DEFAULT '#7c5cff',
  kids BOOLEAN NOT NULL DEFAULT false,
  pin_hash TEXT,
  created_at TIMESTAMP NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_user_profiles_user ON user_profiles(user_id);
-- The main profile's optional PIN (asked when switching to it from another profile).
ALTER TABLE users ADD COLUMN IF NOT EXISTS profile_pin_hash TEXT;

-- ---- watch progress per profile + watched marks ------------------------------------------------------
ALTER TABLE media_watch_progress ADD COLUMN IF NOT EXISTS profile_id BIGINT NOT NULL DEFAULT 0;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'media_watch_progress_pkey' AND array_length(conkey, 1) = 2) THEN
    ALTER TABLE media_watch_progress DROP CONSTRAINT media_watch_progress_pkey;
    ALTER TABLE media_watch_progress ADD PRIMARY KEY (user_id, profile_id, media_id);
  END IF;
END $$;
CREATE INDEX IF NOT EXISTS idx_watch_progress_profile_updated ON media_watch_progress(user_id, profile_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS media_watched (
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  profile_id BIGINT NOT NULL DEFAULT 0,
  media_id BIGINT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
  finished_at TIMESTAMP NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, profile_id, media_id)
);

-- ---- play queue --------------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS play_queue (
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  profile_id BIGINT NOT NULL DEFAULT 0,
  media_id BIGINT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
  position DOUBLE PRECISION NOT NULL,
  added_at TIMESTAMP NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, profile_id, media_id)
);
CREATE INDEX IF NOT EXISTS idx_play_queue_order ON play_queue(user_id, profile_id, position);

-- ---- timestamp notes ---------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS media_notes (
  id BIGSERIAL PRIMARY KEY,
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  profile_id BIGINT NOT NULL DEFAULT 0,
  media_id BIGINT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
  at_seconds REAL NOT NULL,
  label TEXT NOT NULL DEFAULT '',
  created_at TIMESTAMP NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_media_notes_media ON media_notes(user_id, profile_id, media_id);
CREATE INDEX IF NOT EXISTS idx_media_notes_recent ON media_notes(user_id, profile_id, created_at DESC);

-- ---- hide & mute -------------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS hidden_media (
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  profile_id BIGINT NOT NULL DEFAULT 0,
  media_id BIGINT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
  created_at TIMESTAMP NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, profile_id, media_id)
);
CREATE TABLE IF NOT EXISTS muted_tags (
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  profile_id BIGINT NOT NULL DEFAULT 0,
  tag TEXT NOT NULL,
  created_at TIMESTAMP NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, profile_id, tag)
);
CREATE TABLE IF NOT EXISTS muted_creators (
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  profile_id BIGINT NOT NULL DEFAULT 0,
  creator_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  created_at TIMESTAMP NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, profile_id, creator_id)
);

-- ---- remembered player choices per creator ------------------------------------------------------------
CREATE TABLE IF NOT EXISTS creator_prefs (
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  profile_id BIGINT NOT NULL DEFAULT 0,
  creator_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  speed REAL,
  quality TEXT,
  captions BOOLEAN,
  updated_at TIMESTAMP NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, profile_id, creator_id)
);

-- ---- media analysis ----------------------------------------------------------------------------------
ALTER TABLE media_items ADD COLUMN IF NOT EXISTS duration_seconds REAL;
ALTER TABLE media_items ADD COLUMN IF NOT EXISTS premiere BOOLEAN NOT NULL DEFAULT false;
CREATE INDEX IF NOT EXISTS idx_media_items_video_duration ON media_items(duration_seconds) WHERE deleted_at IS NULL AND media_kind = 'video';
CREATE INDEX IF NOT EXISTS idx_media_items_premieres ON media_items(publish_at) WHERE premiere AND deleted_at IS NULL;

-- One audio decode per video: integrated loudness, silent stretches and a
-- 5-per-second 16-bit fingerprint (intro / recap / credits matching).
CREATE TABLE IF NOT EXISTS media_audio (
  media_id BIGINT PRIMARY KEY REFERENCES media_items(id) ON DELETE CASCADE,
  status TEXT NOT NULL,
  lufs REAL,
  peak_db REAL,
  duration REAL,
  silences JSONB,
  fp BYTEA,
  skips_checked_at TIMESTAMP,
  error TEXT,
  analyzed_at TIMESTAMP NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS media_skips (
  media_id BIGINT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,
  start_s REAL NOT NULL,
  end_s REAL NOT NULL,
  matched_with BIGINT,
  created_at TIMESTAMP NOT NULL DEFAULT now(),
  PRIMARY KEY (media_id, kind)
);

CREATE TABLE IF NOT EXISTS media_sponsor (
  media_id BIGINT PRIMARY KEY REFERENCES media_items(id) ON DELETE CASCADE,
  segments JSONB NOT NULL DEFAULT '[]',
  fetched_at TIMESTAMP NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS media_chapters (
  media_id BIGINT PRIMARY KEY REFERENCES media_items(id) ON DELETE CASCADE,
  chapters JSONB NOT NULL DEFAULT '[]',
  source TEXT NOT NULL,
  created_at TIMESTAMP NOT NULL DEFAULT now()
);

ALTER TABLE media_transcripts ADD COLUMN IF NOT EXISTS translation_status TEXT;
ALTER TABLE media_transcripts ADD COLUMN IF NOT EXISTS translated_at TIMESTAMP;

-- ---- series ------------------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS series (
  id BIGSERIAL PRIMARY KEY,
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  title TEXT NOT NULL,
  source TEXT NOT NULL DEFAULT 'auto',
  auto_key TEXT,
  created_at TIMESTAMP NOT NULL DEFAULT now(),
  updated_at TIMESTAMP NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_series_auto_key ON series(user_id, auto_key) WHERE auto_key IS NOT NULL;
CREATE TABLE IF NOT EXISTS series_items (
  series_id BIGINT NOT NULL REFERENCES series(id) ON DELETE CASCADE,
  media_id BIGINT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
  season INT NOT NULL DEFAULT 1,
  episode INT NOT NULL,
  PRIMARY KEY (series_id, media_id)
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_series_items_media ON series_items(media_id);
CREATE INDEX IF NOT EXISTS idx_series_items_order ON series_items(series_id, season, episode);

-- ---- premieres ---------------------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS premiere_reminders (
  media_id BIGINT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  created_at TIMESTAMP NOT NULL DEFAULT now(),
  notified_at TIMESTAMP,
  PRIMARY KEY (media_id, user_id)
);

-- ---- browsing ----------------------------------------------------------------------------------------
ALTER TABLE saved_searches ADD COLUMN IF NOT EXISTS pin_home BOOLEAN NOT NULL DEFAULT false;
CREATE INDEX IF NOT EXISTS idx_media_items_title_trgm ON media_items USING gin (lower(title) gin_trgm_ops) WHERE deleted_at IS NULL;
