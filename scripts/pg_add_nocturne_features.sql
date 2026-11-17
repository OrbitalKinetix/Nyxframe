-- Nocturne features (2026-11-16): replay heatmap + colour palettes.
-- Watch parties, clips, scenes, variants, constellations and embeds keep
-- no rows of their own (memory / cache files / computed from media_items).
--
-- Apply: docker exec -i postgres_local psql -U botuser -d image_gallery < scripts/pg_add_nocturne_features.sql

BEGIN;

-- Replay heatmap: per video, how often each of 100 equal slices was played
-- (each viewing session adds at most 3 per slice), and how many sessions.
CREATE TABLE IF NOT EXISTS media_watch_heat (
    media_id   bigint PRIMARY KEY REFERENCES media_items(id) ON DELETE CASCADE,
    bins       bigint[] NOT NULL,
    sessions   bigint NOT NULL DEFAULT 0,
    updated_at timestamp without time zone NOT NULL DEFAULT now()
);

-- Colour palette: up to 6 "#rrggbb" colours, most prominent first, comma
-- separated. NULL = not worked out yet; '' = no thumbnail to read.
ALTER TABLE media_items ADD COLUMN IF NOT EXISTS palette text;

COMMIT;
