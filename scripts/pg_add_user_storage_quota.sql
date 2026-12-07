-- Per-account storage quota override (2026-12-06), optional.
-- The server's default quota is GALLERY_USER_QUOTA_GB (0 = none; site
-- owners never have one). This column lets one account differ:
--   NULL = the default, 0 = no limit, N = N bytes.
-- The server reads it through to_jsonb(users), so it works with or without
-- this column; apply it only to set per-account values.
--   docker exec -i postgres_local psql -U botuser -d image_gallery < scripts/pg_add_user_storage_quota.sql
-- Example: UPDATE users SET storage_quota_bytes = 100::bigint * 1024 * 1024 * 1024 WHERE username = '...';
-- Undo: ALTER TABLE users DROP COLUMN IF EXISTS storage_quota_bytes;
ALTER TABLE users ADD COLUMN IF NOT EXISTS storage_quota_bytes BIGINT;
