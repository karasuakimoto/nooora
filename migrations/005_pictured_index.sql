-- Partial index so drop rolls over pictured cards skip unpictured rows fast.
CREATE INDEX IF NOT EXISTS card_templates_pictured_idx
    ON card_templates (template_id)
    WHERE base_image_url IS NOT NULL AND base_image_url <> '';
