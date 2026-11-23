-- Background music overhaul (server/src/music.rs). Apply once:
--   docker exec -i postgres_local psql -U <user> -d image_gallery < scripts/pg_music_overhaul.sql
-- Tracks move out of the database into files (<drive>/_music/<id>/), loudness
-- normalised; the old BYTEA content is cleared by the server's migration pass.

ALTER TABLE background_music ALTER COLUMN content DROP NOT NULL;
ALTER TABLE background_music
  ADD COLUMN IF NOT EXISTS artist TEXT NOT NULL DEFAULT '',
  ADD COLUMN IF NOT EXISTS album TEXT NOT NULL DEFAULT '',
  ADD COLUMN IF NOT EXISTS duration_seconds REAL NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS loudness_lufs REAL,
  ADD COLUMN IF NOT EXISTS storage_path TEXT,
  ADD COLUMN IF NOT EXISTS original_path TEXT,
  ADD COLUMN IF NOT EXISTS art_path TEXT,
  ADD COLUMN IF NOT EXISTS enabled BOOLEAN NOT NULL DEFAULT true,
  ADD COLUMN IF NOT EXISTS trim_start REAL NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS trim_end REAL NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS volume_db REAL NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS stations TEXT[] NOT NULL DEFAULT '{}',
  ADD COLUMN IF NOT EXISTS plays BIGINT NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS skips BIGINT NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS completes BIGINT NOT NULL DEFAULT 0,
  ADD COLUMN IF NOT EXISTS source_url TEXT,
  ADD COLUMN IF NOT EXISTS version BIGINT NOT NULL DEFAULT 1,
  ADD COLUMN IF NOT EXISTS updated_at TIMESTAMP NOT NULL DEFAULT now();

-- Stations / moods. "night" plays automatically after dark for listeners on "auto".
CREATE TABLE IF NOT EXISTS music_stations (
  slug TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  description TEXT NOT NULL DEFAULT '',
  color TEXT NOT NULL DEFAULT '#8b5cff',
  enabled BOOLEAN NOT NULL DEFAULT true,
  sort_order INT NOT NULL DEFAULT 0
);
INSERT INTO music_stations (slug, name, description, color, sort_order) VALUES
  ('chill', 'Chill', 'Soft and easy', '#5ec8ff', 1),
  ('night', 'Night', 'After dark (plays on its own from 22:00)', '#8b5cff', 2),
  ('focus', 'Focus', 'No surprises, steady', '#35c48b', 3),
  ('hype', 'Hype', 'Energy', '#ff4fd8', 4)
ON CONFLICT (slug) DO NOTHING;

-- Each listener's music settings, the same on the site, iPhone and Apple TV.
CREATE TABLE IF NOT EXISTS music_prefs (
  user_id BIGINT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
  volume REAL NOT NULL DEFAULT 1,
  station TEXT NOT NULL DEFAULT 'auto',
  muted BOOLEAN NOT NULL DEFAULT false,
  crossfade BOOLEAN NOT NULL DEFAULT true,
  radio BOOLEAN NOT NULL DEFAULT false,
  updated_at TIMESTAMP NOT NULL DEFAULT now()
);

-- "Never play this for me again".
CREATE TABLE IF NOT EXISTS music_hidden (
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  track_id BIGINT NOT NULL REFERENCES background_music(id) ON DELETE CASCADE,
  created_at TIMESTAMP NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, track_id)
);
