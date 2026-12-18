//! Account syncing (2026-12-18): signed-in devices and "sign out everywhere"
//! (`sessions`), one live change stream per device with change cursors
//! (`hub`), handoff between devices (`handoff`), which device keeps which
//! offline video (`devices`), several accounts on one browser (`accounts`)
//! and importing YouTube subscriptions (`subs`).
//!
//! Schema: [`SCHEMA`] (also `scripts/pg_add_sync.sql`), run once at start;
//! every feature stands down with one log line until it applied, and each
//! one can be switched off with `GALLERY_DISABLE_<NAME>=1` (`sync_stream`,
//! `handoff`, `device_downloads`, `accounts`, `subs_import`, `new_device_alert`).

pub mod accounts;
pub mod devices;
pub mod handoff;
pub mod hub;
pub mod sessions;
pub mod subs;

use std::sync::atomic::{AtomicBool, Ordering};

pub const SCHEMA: &str = "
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
";

static READY: AtomicBool = AtomicBool::new(false);

pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

/// Switched off with `GALLERY_DISABLE_<NAME>=1`, or the schema isn't there.
pub fn off(name: &str) -> bool {
    !ready() || crate::upgrades::off(name)
}

/// Applies the schema and loads the in-memory session state.
pub async fn start(app: &crate::app::AppRef) {
    match app.db.batch(SCHEMA).await {
        Ok(()) => {
            READY.store(true, Ordering::Relaxed);
            println!("[nyxframe] sync schema: ok");
            sessions::load(app).await;
        }
        Err(e) => println!("[nyxframe] WARNING: sync schema failed (apply scripts/pg_add_sync.sql): {e}"),
    }
}
