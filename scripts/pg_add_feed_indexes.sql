-- Feed paging (2026-12-06): an index that matches the list order nearly every
-- page uses, so the id step of `media::paged_sql` reads the first rows of an index
-- and stops, instead of scanning all of media_items (16 MB for 5.6k posts:
-- descriptions + the stored text_search tsvector) and sorting it.
--   newest first: m.pinned_at DESC NULLS LAST, m.created_at DESC  (home, browse, category, feeds)
-- (No index on views: every view bumps it, and an index on it would stop those
-- updates from being HOT updates.)
-- Safe to run live (CONCURRENTLY: no write lock). Run outside a transaction:
--   docker exec -i postgres_local psql -U botuser -d image_gallery < scripts/pg_add_feed_indexes.sql
-- Check afterwards (expect "Index Scan using idx_media_items_feed_recent" under the Limit):
--   EXPLAIN SELECT m.id FROM media_items m WHERE m.deleted_at IS NULL AND m.visibility='public'
--     ORDER BY m.pinned_at DESC NULLS LAST, m.created_at DESC LIMIT 60;
-- Undo: DROP INDEX CONCURRENTLY idx_media_items_feed_recent;
CREATE INDEX CONCURRENTLY IF NOT EXISTS idx_media_items_feed_recent
  ON media_items (pinned_at DESC NULLS LAST, created_at DESC) WHERE deleted_at IS NULL;
ANALYZE media_items;
