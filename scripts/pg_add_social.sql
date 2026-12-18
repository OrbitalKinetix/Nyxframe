-- Social part 2 (2026-12-18). The server applies this itself at start
-- (rust/server/src/talk/mod.rs SCHEMA); kept here for manual use.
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
