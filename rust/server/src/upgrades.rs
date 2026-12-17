//! Schema for the 2026-12-17 upload + playlist upgrades. The same SQL is in
//! `scripts/pg_add_upload_playlist_upgrades.sql` for applying by hand; the
//! server also runs it once at start (every statement is IF NOT EXISTS), so
//! a deploy never waits on a manual step. A failure is logged, not fatal:
//! the features that need a column then answer with what they have.

pub const SCHEMA: &str = "
-- Uploads: drafts kept on the server (any device).
CREATE TABLE IF NOT EXISTS upload_drafts (
  id BIGSERIAL PRIMARY KEY,
  user_id BIGINT NOT NULL,
  name TEXT NOT NULL DEFAULT 'Draft',
  fields JSONB NOT NULL DEFAULT '{}'::jsonb,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS upload_drafts_user_idx ON upload_drafts (user_id, updated_at DESC);

-- Playlists: channel id (WebSub + RSS), cheap checks, removed videos, more
-- filters, quality, health, weekly digest, other sites.
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS channel_id TEXT;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS rss_checked_at TIMESTAMPTZ;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS websub_until TIMESTAMPTZ;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS websub_secret TEXT;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS on_removed TEXT NOT NULL DEFAULT 'keep';
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS min_views BIGINT;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS published_after DATE;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS skip_reuploads BOOLEAN NOT NULL DEFAULT true;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS quality TEXT NOT NULL DEFAULT '1080';
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS squeeze BOOLEAN NOT NULL DEFAULT true;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS fail_streak INTEGER NOT NULL DEFAULT 0;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS last_success_at TIMESTAMPTZ;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS alerted_at TIMESTAMPTZ;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS digest BOOLEAN NOT NULL DEFAULT false;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS digest_sent_at TIMESTAMPTZ;
ALTER TABLE playlist_imports ADD COLUMN IF NOT EXISTS site TEXT NOT NULL DEFAULT 'youtube';
ALTER TABLE playlist_import_items ADD COLUMN IF NOT EXISTS gone_at TIMESTAMPTZ;
ALTER TABLE playlist_import_items ADD COLUMN IF NOT EXISTS view_count BIGINT;
ALTER TABLE playlist_import_items ADD COLUMN IF NOT EXISTS upload_date DATE;
ALTER TABLE playlist_import_items ADD COLUMN IF NOT EXISTS url TEXT;
-- Other sites (Vimeo, Twitch, Dailymotion) are a third source kind.
DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname='playlist_imports_source_kind' AND pg_get_constraintdef(oid) LIKE '%site%') THEN
    ALTER TABLE playlist_imports DROP CONSTRAINT IF EXISTS playlist_imports_source_kind;
    ALTER TABLE playlist_imports ADD CONSTRAINT playlist_imports_source_kind CHECK (source_kind IN ('playlist', 'channel', 'site'));
  END IF;
END $$;
ALTER TABLE media_items ADD COLUMN IF NOT EXISTS squeeze_opt_out BOOLEAN NOT NULL DEFAULT false;
-- Premieres / live streams that failed before they could be waited for: back in the queue.
UPDATE playlist_import_items SET status='pending', attempts=0, error=NULL, retry_at=NULL
  WHERE status='failed' AND (error ILIKE '%premieres in%' OR error ILIKE '%live event%');
-- Watching now, on the watch page: one row per viewer per video, refreshed
-- every 30 s while playing (unlogged: losing it on a crash is fine).
CREATE UNLOGGED TABLE IF NOT EXISTS media_presence (
  media_id BIGINT NOT NULL,
  viewer TEXT NOT NULL,
  seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (media_id, viewer)
);
CREATE INDEX IF NOT EXISTS media_presence_seen_idx ON media_presence (seen_at);
CREATE INDEX IF NOT EXISTS playlist_imports_channel_idx ON playlist_imports (channel_id) WHERE channel_id IS NOT NULL;
";

static READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether SCHEMA applied. Everything that reads its tables / columns checks
/// this first and stands down (with one log line) instead of failing every
/// pass when the database user couldn't ALTER.
pub fn ready() -> bool {
    READY.load(std::sync::atomic::Ordering::Relaxed)
}

/// A feature switched off with GALLERY_DISABLE_<NAME>=1 (websub, handoff,
/// presence, removed_actions, previews, feed_checks): a way out without a
/// rebuild if one misbehaves.
pub fn off(name: &str) -> bool {
    std::env::var(format!("GALLERY_DISABLE_{}", name.to_uppercase())).is_ok_and(|v| matches!(v.trim(), "1" | "true" | "yes" | "on"))
}

/// Logged once per feature when it stands down because the schema isn't there.
pub fn not_ready(feature: &str) -> bool {
    if ready() {
        return false;
    }
    static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.iter().any(|f| f == feature) {
        println!("[nyxframe] {feature}: off until scripts/pg_add_upload_playlist_upgrades.sql is applied");
        said.push(feature.to_string());
    }
    true
}

/// Runs SCHEMA once at start.
pub async fn ensure(app: &crate::app::App) {
    match app.db.batch(SCHEMA).await {
        Ok(()) => {
            READY.store(true, std::sync::atomic::Ordering::Relaxed);
            println!("[nyxframe] schema upgrades: ok")
        }
        Err(e) => println!("[nyxframe] WARNING: schema upgrades failed (apply scripts/pg_add_upload_playlist_upgrades.sql): {e}"),
    }
}
