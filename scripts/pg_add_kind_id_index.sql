-- Warmer / backfill listing (2026-12-06): the most-called media_items query
-- (229k calls since 2026-11-25, image warmer + video jobs)
--   SELECT ... FROM media_items m WHERE m.media_kind = $2 AND m.deleted_at IS NULL
--     AND m.id < $1 ORDER BY m.id DESC LIMIT $3
-- walks the primary key backwards and filters out the other kind
-- (EXPLAIN ANALYZE: 2,153 rows removed for 42 kept, 2.7 ms). This index
-- reads only the wanted kind's live rows.
-- Safe to run live (CONCURRENTLY: no write lock). Run outside a transaction:
--   docker exec -i postgres_local psql -U botuser -d image_gallery < scripts/pg_add_kind_id_index.sql
-- Check afterwards (expect "Index Scan using idx_media_items_kind_id_live"):
--   EXPLAIN SELECT m.id FROM media_items m WHERE m.media_kind = 'video'
--     AND m.deleted_at IS NULL AND m.id < 3000 ORDER BY m.id DESC LIMIT 200;
-- Undo: DROP INDEX CONCURRENTLY idx_media_items_kind_id_live;
CREATE INDEX CONCURRENTLY IF NOT EXISTS idx_media_items_kind_id_live
  ON media_items (media_kind, id DESC) WHERE deleted_at IS NULL;
ANALYZE media_items;
