-- Admin > Speed: Postgres's own per-statement timings.
-- Needs `shared_preload_libraries=pg_stat_statements` on the server (web-stack
-- docker-compose.yml passes it to postgres_local). Then, as a superuser, in the
-- Nyxframe database:
--   docker exec -i postgres_local psql -U <superuser> -d image_gallery < scripts/pg_add_speed.sql
CREATE EXTENSION IF NOT EXISTS pg_stat_statements;
-- The app's role (owner of media_items) may read every statement's text and
-- reset the counters from Admin > Speed.
DO $$
DECLARE r text;
BEGIN
  SELECT tableowner INTO r FROM pg_tables WHERE schemaname = 'public' AND tablename = 'media_items';
  IF r IS NOT NULL THEN
    EXECUTE format('GRANT pg_read_all_stats TO %I', r);
    EXECUTE format('GRANT EXECUTE ON FUNCTION pg_stat_statements_reset(oid, oid, bigint, boolean) TO %I', r);
  END IF;
END $$;
