-- Prevent a seller from creating duplicate active listings for the same cosmetic.
CREATE UNIQUE INDEX IF NOT EXISTS market_one_active_cosmetic_idx
    ON market_listings (seller_id, cosmetic_id)
    WHERE status = 'active' AND cosmetic_id IS NOT NULL;
