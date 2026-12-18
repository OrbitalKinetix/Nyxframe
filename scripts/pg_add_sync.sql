-- Account syncing (2026-12-18): devices, sign out everywhere, one-time TOTP codes,
-- offline copies per device. The server also runs this at start (rust/server/src/sync/mod.rs).
-- One row per signed-in device (the token's `sid`, stored hashed).
CREATE TABLE IF NOT EXISTS user_sessions (
  sid_hash TEXT PRIMARY KEY,
  user_id BIGINT NOT NULL,
  device TEXT,
  kind TEXT,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  revoked_at TIMESTAMPTZ,
  profile_lock BIGINT
);
CREATE INDEX IF NOT EXISTS user_sessions_user_idx ON user_sessions (user_id, last_seen_at DESC);
CREATE INDEX IF NOT EXISTS user_sessions_revoked_idx ON user_sessions (revoked_at) WHERE revoked_at IS NOT NULL;
-- Tokens issued before this moment no longer work (sign out everywhere).
ALTER TABLE users ADD COLUMN IF NOT EXISTS sessions_valid_after BIGINT;
-- The last 30 s TOTP step used: a code works once.
ALTER TABLE users ADD COLUMN IF NOT EXISTS totp_last_step BIGINT;
-- Offline copies per device (reported by the device, capped).
CREATE TABLE IF NOT EXISTS device_downloads (
  sid_hash TEXT NOT NULL,
  user_id BIGINT NOT NULL,
  media_id BIGINT NOT NULL,
  quality TEXT,
  bytes BIGINT NOT NULL DEFAULT 0,
  remove_requested BOOLEAN NOT NULL DEFAULT false,
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (sid_hash, media_id)
);
CREATE INDEX IF NOT EXISTS device_downloads_user_idx ON device_downloads (user_id);
