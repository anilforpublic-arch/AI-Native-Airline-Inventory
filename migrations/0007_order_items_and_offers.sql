-- 0007: Order items and order offers (ONE Order decomposition)
--
-- order_items was already created idempotently by 0006; recreate here with
-- IF NOT EXISTS so 0007 is safe to run after 0006 on fresh and existing DBs.
-- order_offers is new: links an order to the accepted offer it was created from.

-- Order items (ONE Order decomposition; EMD-style ancillary line items)
CREATE TABLE IF NOT EXISTS order_items (
    id UUID PRIMARY KEY,
    order_id UUID NOT NULL REFERENCES orders (id) ON DELETE CASCADE,
    item_type TEXT NOT NULL CHECK (item_type IN ('flight', 'ancillary', 'bundle', 'service', 'tax_fee')),
    product_id UUID REFERENCES products (id),
    description TEXT NOT NULL DEFAULT '',
    unit_amount NUMERIC(12, 2) NOT NULL DEFAULT 0,
    quantity INTEGER NOT NULL DEFAULT 1 CHECK (quantity > 0),
    amount NUMERIC(12, 2) NOT NULL DEFAULT 0,
    currency TEXT NOT NULL DEFAULT 'USD' CHECK (currency ~ '^[A-Z]{3}$'),
    metadata JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS order_items_order_idx ON order_items (order_id);
CREATE INDEX IF NOT EXISTS order_items_product_idx ON order_items (product_id);

DROP TRIGGER IF EXISTS update_order_items_updated_at ON order_items;
CREATE TRIGGER update_order_items_updated_at BEFORE UPDATE ON order_items
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

-- Order offers: links an order to the accepted offer it was created from
CREATE TABLE IF NOT EXISTS order_offers (
    id UUID PRIMARY KEY,
    order_id UUID NOT NULL REFERENCES orders (id) ON DELETE CASCADE,
    offer_id UUID NOT NULL REFERENCES offers (id),
    amount NUMERIC(12, 2) NOT NULL DEFAULT 0,
    currency TEXT NOT NULL DEFAULT 'USD' CHECK (currency ~ '^[A-Z]{3}$'),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS order_offers_order_idx ON order_offers (order_id);
CREATE INDEX IF NOT EXISTS order_offers_offer_idx ON order_offers (offer_id);

DROP TRIGGER IF EXISTS update_order_offers_updated_at ON order_offers;
CREATE TRIGGER update_order_offers_updated_at BEFORE UPDATE ON order_offers
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();
