-- 0005: Product lifecycle states (decision Q19: four stored lifecycle states)
-- Replaces the 0002 boolean `is_active` column with the full product-core
-- lifecycle enum: draft -> active -> deprecated -> retired (workflow-gated).
-- product-service code (ProductRow / INSERT / UPDATE / list filters) depends
-- on this column existing.

ALTER TABLE products
    ADD COLUMN IF NOT EXISTS lifecycle TEXT NOT NULL DEFAULT 'draft'
    CHECK (lifecycle IN ('draft', 'active', 'deprecated', 'retired'));

-- Backfill from the legacy boolean:
--   is_active = true  -> 'active'
--   is_active = false -> 'retired' (terminal and conservative: an inactive
--                        product must not silently become sellable again)
UPDATE products
SET lifecycle = CASE WHEN is_active THEN 'active' ELSE 'retired' END;

DROP INDEX IF EXISTS products_active_idx;
ALTER TABLE products DROP COLUMN IF EXISTS is_active;

CREATE INDEX IF NOT EXISTS products_lifecycle_idx ON products (lifecycle);