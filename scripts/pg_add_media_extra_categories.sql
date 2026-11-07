-- Adds media_item_categories: the extra categories a post is also listed
-- in (a second and third one, positions 2 and 3; the main category stays
-- media_items.category_id, and subcategories stay under the main one).
-- Category pages, counts, feeds and filters match a post by its main
-- category or any of these.
--
-- Idempotent: safe to re-run.

CREATE TABLE IF NOT EXISTS media_item_categories (
  media_id BIGINT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
  category_id BIGINT NOT NULL REFERENCES categories(id) ON DELETE CASCADE,
  position SMALLINT NOT NULL CHECK (position BETWEEN 2 AND 3),
  PRIMARY KEY (media_id, category_id)
);

CREATE INDEX IF NOT EXISTS idx_media_item_categories_category ON media_item_categories(category_id, media_id);
