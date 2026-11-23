-- Local AI (rust/ml, server/src/localai.rs): Whisper transcripts and CLIP
-- embeddings. Apply once:
--   docker exec -i postgres_local psql -U <user> -d image_gallery < scripts/pg_add_local_ai.sql

-- One row per video the captioner has looked at. status: done (captions
-- written), none (no speech), too_long, failed (retried after 7 days).
CREATE TABLE IF NOT EXISTS media_transcripts (
  media_id BIGINT PRIMARY KEY REFERENCES media_items(id) ON DELETE CASCADE,
  status TEXT NOT NULL,
  language TEXT,
  text TEXT NOT NULL DEFAULT '',
  segments JSONB NOT NULL DEFAULT '[]'::jsonb,
  model TEXT,
  seconds_taken REAL,
  created_at TIMESTAMP NOT NULL DEFAULT now(),
  text_search tsvector GENERATED ALWAYS AS (to_tsvector('simple', coalesce(text, ''))) STORED
);
CREATE INDEX IF NOT EXISTS idx_media_transcripts_search ON media_transcripts USING GIN (text_search);
CREATE INDEX IF NOT EXISTS idx_media_transcripts_status ON media_transcripts (status, created_at);

-- CLIP image embedding of each picture / video poster (512 f32, little endian).
CREATE TABLE IF NOT EXISTS media_embeddings (
  media_id BIGINT PRIMARY KEY REFERENCES media_items(id) ON DELETE CASCADE,
  model TEXT NOT NULL,
  embedding BYTEA NOT NULL,
  created_at TIMESTAMP NOT NULL DEFAULT now()
);
