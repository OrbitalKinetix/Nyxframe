//! Social, part 2 (2026-12-18, plan section 2).
//!
//! | Piece | What |
//! | --- | --- |
//! | [`prefs`] | per-person social settings (`users.social`): comment controls, DM muted words, read receipts, presence, notification types, quiet hours, digest |
//! | [`comments`] | creator heart, pinned comment, held comments (held words, slow mode, followers only, restricted people), mention cap |
//! | [`reposts`] | repost a post with a note |
//! | [`circle`] | close friends, presence (off by default), friends watching now, watch-party invites |
//! | [`collab`] | shared collections (invite people to add to yours) |
//! | [`dm`] | message reactions, reply-to, read receipts, muted words, restrict |
//! | [`posts`] | community posts: text, a picture, a poll |
//! | [`reports`] | reports at a moment of a video; the reporter hears the outcome |
//!
//! Every write is rate limited, every list capped, and each piece has a
//! kill switch (`GALLERY_DISABLE_<NAME>`); nothing runs until the schema is in.

pub mod circle;
pub mod collab;
pub mod comments;
pub mod dm;
pub mod posts;
pub mod prefs;
pub mod reports;
pub mod reposts;

use std::sync::atomic::{AtomicBool, Ordering};

pub const SCHEMA: &str = "
ALTER TABLE users ADD COLUMN IF NOT EXISTS social JSONB NOT NULL DEFAULT '{}'::jsonb;
ALTER TABLE media_comments ADD COLUMN IF NOT EXISTS hearted_at TIMESTAMPTZ;
ALTER TABLE media_comments ADD COLUMN IF NOT EXISTS held_at TIMESTAMPTZ;
ALTER TABLE media_items ADD COLUMN IF NOT EXISTS pinned_comment_id BIGINT;
CREATE TABLE IF NOT EXISTS reposts (
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  media_id BIGINT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
  note TEXT,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, media_id)
);
CREATE INDEX IF NOT EXISTS idx_reposts_media ON reposts (media_id);
CREATE TABLE IF NOT EXISTS close_friends (
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  friend_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, friend_id)
);
CREATE TABLE IF NOT EXISTS collection_members (
  collection_id BIGINT NOT NULL REFERENCES media_collections(id) ON DELETE CASCADE,
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  invited_by BIGINT NOT NULL,
  accepted_at TIMESTAMPTZ,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (collection_id, user_id)
);
CREATE INDEX IF NOT EXISTS idx_collection_members_user ON collection_members (user_id);
ALTER TABLE user_messages ADD COLUMN IF NOT EXISTS reply_to_id BIGINT;
ALTER TABLE user_messages ADD COLUMN IF NOT EXISTS muted BOOLEAN NOT NULL DEFAULT false;
CREATE TABLE IF NOT EXISTS message_reactions (
  message_id BIGINT NOT NULL REFERENCES user_messages(id) ON DELETE CASCADE,
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  emoji TEXT NOT NULL,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (message_id, user_id)
);
CREATE TABLE IF NOT EXISTS community_posts (
  id BIGSERIAL PRIMARY KEY,
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  body TEXT NOT NULL DEFAULT '',
  media_id BIGINT REFERENCES media_items(id) ON DELETE SET NULL,
  poll JSONB,
  vis TEXT NOT NULL DEFAULT 'public',
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  deleted_at TIMESTAMPTZ
);
CREATE INDEX IF NOT EXISTS idx_community_posts_user ON community_posts (user_id, created_at DESC) WHERE deleted_at IS NULL;
CREATE TABLE IF NOT EXISTS community_votes (
  post_id BIGINT NOT NULL REFERENCES community_posts(id) ON DELETE CASCADE,
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  choice SMALLINT NOT NULL,
  PRIMARY KEY (post_id, user_id)
);
ALTER TABLE media_reports ADD COLUMN IF NOT EXISTS at_seconds DOUBLE PRECISION;
ALTER TABLE media_reports ADD COLUMN IF NOT EXISTS outcome TEXT;
ALTER TABLE media_reports ADD COLUMN IF NOT EXISTS resolved_at TIMESTAMPTZ;
CREATE TABLE IF NOT EXISTS push_digests (
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  day DATE NOT NULL,
  PRIMARY KEY (user_id, day)
);
";

static READY: AtomicBool = AtomicBool::new(false);

pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

/// True when `name` is switched off or the schema isn't in yet.
pub fn off(name: &str) -> bool {
    !ready() || crate::upgrades::off(name)
}

/// `alias.last_seen_at` as others may see it: only for people who share presence.
pub fn seen(alias: &str) -> String {
    if ready() { format!("(CASE WHEN {alias}.social->>'presence' = 'true' THEN {alias}.last_seen_at END)") } else { format!("{alias}.last_seen_at") }
}

pub async fn start(app: &crate::app::AppRef) {
    match app.db.batch(SCHEMA).await {
        Ok(()) => {
            READY.store(true, Ordering::Relaxed);
            println!("[nyxframe] social schema: ok");
        }
        Err(e) => println!("[nyxframe] WARNING: social schema failed (apply scripts/pg_add_social.sql): {e}"),
    }
}
