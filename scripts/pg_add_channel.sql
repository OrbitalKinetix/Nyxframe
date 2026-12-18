-- Channel page extras + household profile ratings (2026-12-18). The server
-- applies this itself at start (rust/server/src/channel/mod.rs SCHEMA); kept
-- here for manual use.
ALTER TABLE users ADD COLUMN IF NOT EXISTS channel JSONB NOT NULL DEFAULT '{}'::jsonb;
CREATE TABLE IF NOT EXISTS channel_stats (
  user_id BIGINT PRIMARY KEY,
  views BIGINT NOT NULL DEFAULT 0,
  likes BIGINT NOT NULL DEFAULT 0,
  watch_hours DOUBLE PRECISION NOT NULL DEFAULT 0,
  top_tags JSONB NOT NULL DEFAULT '[]'::jsonb,
  calendar JSONB NOT NULL DEFAULT '{}'::jsonb,
  computed_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
ALTER TABLE user_profiles ADD COLUMN IF NOT EXISTS rating TEXT;
ALTER TABLE user_profiles ADD COLUMN IF NOT EXISTS avatar TEXT;
UPDATE user_profiles SET rating = CASE WHEN kids THEN 'kids' ELSE 'adult' END WHERE rating IS NULL;
