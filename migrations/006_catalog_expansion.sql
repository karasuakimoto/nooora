-- Multi-source catalog expansion: source provenance, cross-source series links,
-- resumable sync cursors, and scaling indexes for 100k-300k+ card templates.

ALTER TABLE card_templates
    ADD COLUMN IF NOT EXISTS source TEXT NOT NULL DEFAULT 'seed',
    ADD COLUMN IF NOT EXISTS source_key TEXT;

UPDATE card_templates
SET source = 'anilist'
WHERE anilist_character_id IS NOT NULL
  AND source = 'seed';

UPDATE card_templates
SET source_key = anilist_character_id::text
WHERE anilist_character_id IS NOT NULL
  AND source = 'anilist'
  AND source_key IS NULL;

CREATE UNIQUE INDEX IF NOT EXISTS card_templates_source_key_idx
    ON card_templates (source, source_key)
    WHERE source_key IS NOT NULL;

CREATE INDEX IF NOT EXISTS card_templates_source_idx
    ON card_templates (source);

-- Maps external IDs from AniList (anime & manga), MAL (anime & manga),
-- Shikimori (anime & manga), and VNDB onto canonical series rows without
-- colliding with the anime-only series.anilist_media_id index.
CREATE TABLE IF NOT EXISTS series_external_ids (
    source TEXT NOT NULL,
    external_id TEXT NOT NULL,
    series_id TEXT NOT NULL REFERENCES series (series_id) ON DELETE CASCADE,
    PRIMARY KEY (source, external_id)
);

CREATE INDEX IF NOT EXISTS series_external_ids_series_idx
    ON series_external_ids (series_id);

INSERT INTO series_external_ids (source, external_id, series_id)
SELECT 'anilist_anime', anilist_media_id::text, series_id
FROM series
WHERE anilist_media_id IS NOT NULL
ON CONFLICT DO NOTHING;

-- Resumable sync cursors for long multi-window / keyset crawls.
CREATE TABLE IF NOT EXISTS sync_state (
    source TEXT PRIMARY KEY,
    cursor TEXT,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Accelerates `OR series_name ILIKE $1` in db::cards::search at 100k+ rows.
CREATE INDEX IF NOT EXISTS card_templates_series_name_trgm_idx
    ON card_templates USING gin (series_name gin_trgm_ops);

-- Covering partial index so db::drops::roll_three can scan narrow
-- (template_id, series_id, weight) entries instead of wide heap pages.
CREATE INDEX IF NOT EXISTS card_templates_roll_idx
    ON card_templates (template_id) INCLUDE (series_id, weight)
    WHERE base_image_url IS NOT NULL AND base_image_url <> '';
