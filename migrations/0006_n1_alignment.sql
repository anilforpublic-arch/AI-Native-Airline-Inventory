-- 0006: N1 alignment migration — brings the schema in line with the
-- confirmed decision log (Q9, Q11, Q14, Q15, Q16, Q17, Q25, DD-01..DD-04)
-- and the requirements inventory TODO(N1) list. Idempotent; safe on fresh
-- and existing dev databases.
--
-- NOTE (Q6): forecasts/od_forecasts hypertable conversion is intentionally
-- deferred to N11 (RM iteration) where the producers land; converting now
-- would require re-keying primary keys ahead of any consumer.

-- ---------------------------------------------------------------------------
-- 1. Orders status: canonical 12-variant union (Q11 / CON-02)
--    created -> payment_authorized -> ticketed -> checked_in -> boarded
--    -> flown -> closed; branches: cancelled, refunded, voided, expired, failed
-- ---------------------------------------------------------------------------
ALTER TABLE orders DROP CONSTRAINT IF EXISTS orders_status_check;
ALTER TABLE orders ADD CONSTRAINT orders_status_check CHECK (status IN (
    'created', 'payment_authorized', 'ticketed', 'checked_in', 'boarded',
    'flown', 'closed', 'cancelled', 'refunded', 'voided', 'expired', 'failed'
));

-- ---------------------------------------------------------------------------
-- 2. Customers (Q15 — lightweight entity; PII columns support Q25 DSR)
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS customers (
    id UUID PRIMARY KEY,
    loyalty_number TEXT UNIQUE,
    loyalty_tier TEXT NOT NULL DEFAULT 'blue'
        CHECK (loyalty_tier IN ('blue', 'silver', 'gold', 'platinum')),
    corporate_contract BOOLEAN NOT NULL DEFAULT false,
    -- PII: masked in place by the DSR erasure endpoint (Q25); never hard-deleted
    first_name TEXT,
    last_name TEXT,
    email TEXT,
    phone TEXT,
    date_of_birth DATE,
    version BIGINT NOT NULL DEFAULT 1,
    deleted_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS customers_loyalty_tier_idx ON customers (loyalty_tier);
CREATE INDEX IF NOT EXISTS customers_active_idx ON customers (id) WHERE deleted_at IS NULL;

-- Link existing nullable FK columns (0002 left them unbound)
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'offers_customer_id_fkey') THEN
        ALTER TABLE offers ADD CONSTRAINT offers_customer_id_fkey
            FOREIGN KEY (customer_id) REFERENCES customers (id);
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'orders_customer_id_fkey') THEN
        ALTER TABLE orders ADD CONSTRAINT orders_customer_id_fkey
            FOREIGN KEY (customer_id) REFERENCES customers (id);
    END IF;
END $$;

DROP TRIGGER IF EXISTS update_customers_updated_at ON customers;
CREATE TRIGGER update_customers_updated_at BEFORE UPDATE ON customers
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

-- ---------------------------------------------------------------------------
-- 3. Taxes & fees (Q14 — seeded deterministic schedule, itemized lines)
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS taxes_fees (
    id UUID PRIMARY KEY,
    code TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    geography TEXT NOT NULL CHECK (geography IN ('domestic', 'international', 'all')),
    charge_type TEXT NOT NULL CHECK (charge_type IN ('per_segment', 'percentage')),
    -- per_segment: USD amount; percentage: percent of fare base (e.g. 8.0000 = 8%)
    amount NUMERIC(12, 4) NOT NULL CHECK (amount >= 0),
    is_active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Itemized tax/fee lines on offers and orders (ONE Order-style, Q14)
CREATE TABLE IF NOT EXISTS tax_line_items (
    id UUID PRIMARY KEY,
    owner_type TEXT NOT NULL CHECK (owner_type IN ('offer', 'order')),
    owner_id UUID NOT NULL,
    tax_fee_code TEXT NOT NULL REFERENCES taxes_fees (code),
    description TEXT NOT NULL,
    amount NUMERIC(12, 2) NOT NULL,
    currency TEXT NOT NULL DEFAULT 'USD' CHECK (currency ~ '^[A-Z]{3}$'),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS tax_line_items_owner_idx ON tax_line_items (owner_type, owner_id);
CREATE INDEX IF NOT EXISTS tax_line_items_code_idx ON tax_line_items (tax_fee_code);

-- ---------------------------------------------------------------------------
-- 4. Order items — ONE Order decomposition (FR-ORD-02/04; EMD-style
--    ancillary line items; consumed by N7)
-- ---------------------------------------------------------------------------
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

-- ---------------------------------------------------------------------------
-- 5. Audit log + row triggers (Q9 — all core tables; actor/correlation via
--    session settings app.actor / app.correlation_id set by services)
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS audit_log (
    id BIGSERIAL PRIMARY KEY,
    table_name TEXT NOT NULL,
    record_id UUID,
    action TEXT NOT NULL CHECK (action IN ('INSERT', 'UPDATE', 'DELETE')),
    actor TEXT,
    before_data JSONB,
    after_data JSONB,
    correlation_id TEXT,
    changed_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS audit_log_table_record_idx ON audit_log (table_name, record_id);
CREATE INDEX IF NOT EXISTS audit_log_changed_idx ON audit_log (changed_at);
CREATE INDEX IF NOT EXISTS audit_log_correlation_idx ON audit_log (correlation_id)
    WHERE correlation_id IS NOT NULL;

CREATE OR REPLACE FUNCTION audit_row_change() RETURNS TRIGGER AS $$
DECLARE
    v_actor TEXT := NULLIF(current_setting('app.actor', true), '');
    v_corr TEXT := NULLIF(current_setting('app.correlation_id', true), '');
BEGIN
    -- NOTE: OLD must not be referenced in the INSERT path — plpgsql raises
    -- "record OLD is not assigned yet" when a field of OLD is selected in an
    -- INSERT row trigger, so record_id is read per-branch, never via
    -- COALESCE(OLD.id, NEW.id).
    IF TG_OP = 'DELETE' THEN
        INSERT INTO audit_log (table_name, record_id, action, actor, before_data, after_data, correlation_id)
        VALUES (TG_TABLE_NAME, OLD.id, TG_OP, COALESCE(v_actor, current_user), to_jsonb(OLD), NULL, v_corr);
        RETURN OLD;
    ELSE
        INSERT INTO audit_log (table_name, record_id, action, actor, before_data, after_data, correlation_id)
        VALUES (TG_TABLE_NAME, NEW.id, TG_OP, COALESCE(v_actor, current_user),
                CASE WHEN TG_OP = 'UPDATE' THEN to_jsonb(OLD) END,
                to_jsonb(NEW), v_corr);
        RETURN NEW;
    END IF;
END;
$$ LANGUAGE plpgsql;

DO $$
DECLARE t TEXT;
BEGIN
    FOREACH t IN ARRAY ARRAY[
        'products', 'attributes', 'rules', 'offers', 'orders', 'passengers',
        'inventory_records', 'seat_holds', 'od_pairs', 'od_allocations',
        'guardrail_configs', 'customers', 'ai_recommendations'
    ]
    LOOP
        EXECUTE format('DROP TRIGGER IF EXISTS audit_%I ON %I', t, t);
        EXECUTE format(
            'CREATE TRIGGER audit_%I AFTER INSERT OR UPDATE OR DELETE ON %I
             FOR EACH ROW EXECUTE FUNCTION audit_row_change()', t, t);
    END LOOP;
END $$;

-- ---------------------------------------------------------------------------
-- 6. Attribute inheritance + compatibility (DD-03; FR-PRT-09/10)
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS attribute_overrides (
    id UUID PRIMARY KEY,
    scope_type TEXT NOT NULL CHECK (scope_type IN ('network', 'route', 'flight')),
    route_id TEXT,
    flight_id UUID REFERENCES flights (id) ON DELETE CASCADE,
    attribute_name TEXT NOT NULL,
    attribute_value JSONB NOT NULL,
    precedence INTEGER NOT NULL DEFAULT 0,
    is_active BOOLEAN NOT NULL DEFAULT true,
    version BIGINT NOT NULL DEFAULT 1,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (
        (scope_type = 'network' AND route_id IS NULL AND flight_id IS NULL)
        OR (scope_type = 'route' AND route_id IS NOT NULL AND flight_id IS NULL)
        OR (scope_type = 'flight' AND flight_id IS NOT NULL AND route_id IS NULL)
    )
);

CREATE UNIQUE INDEX IF NOT EXISTS attribute_overrides_unique_idx
    ON attribute_overrides (scope_type, COALESCE(route_id, ''), COALESCE(CAST(flight_id AS text), ''), attribute_name)
    WHERE is_active;

CREATE INDEX IF NOT EXISTS attribute_overrides_flight_idx ON attribute_overrides (flight_id)
    WHERE flight_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS attribute_overrides_route_idx ON attribute_overrides (route_id)
    WHERE route_id IS NOT NULL;

DROP TRIGGER IF EXISTS update_attribute_overrides_updated_at ON attribute_overrides;
CREATE TRIGGER update_attribute_overrides_updated_at BEFORE UPDATE ON attribute_overrides
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

-- Compatibility matrix: which attribute value on a product permits which
-- ancillary/service categories or codes to attach (FR-PRT-10)
CREATE TABLE IF NOT EXISTS attribute_compatibility (
    id UUID PRIMARY KEY,
    product_id UUID NOT NULL REFERENCES products (id) ON DELETE CASCADE,
    attribute_name TEXT NOT NULL,
    attribute_value JSONB NOT NULL,
    allowed_categories JSONB NOT NULL DEFAULT '[]',
    allowed_product_codes JSONB NOT NULL DEFAULT '[]',
    is_active BOOLEAN NOT NULL DEFAULT true,
    version BIGINT NOT NULL DEFAULT 1,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS attribute_compatibility_unique_idx
    ON attribute_compatibility (product_id, attribute_name, CAST(attribute_value AS text))
    WHERE is_active;

DROP TRIGGER IF EXISTS update_attribute_compatibility_updated_at ON attribute_compatibility;
CREATE TRIGGER update_attribute_compatibility_updated_at BEFORE UPDATE ON attribute_compatibility
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

-- ---------------------------------------------------------------------------
-- 7. Ancillary count-based capacity records (DD-02; FR-PRT-03/FR-INV-12)
--    inventory_records gains 'ancillary_cap' record_type + nullable product_id.
--    Consumption logic lands in N3/N6; the schema enables it now.
-- ---------------------------------------------------------------------------
ALTER TABLE inventory_records ADD COLUMN IF NOT EXISTS product_id UUID REFERENCES products (id);

-- Replace the inline/unnamed CHECKs with explicit named ones covering the
-- three record shapes. (Dropping every CHECK on the table first avoids
-- guessing Postgres' auto-assigned names for the 0001 table-level CHECKs.)
DO $$
DECLARE c RECORD;
BEGIN
    FOR c IN SELECT conname FROM pg_constraint
             WHERE conrelid = 'inventory_records'::regclass AND contype = 'c'
    LOOP
        EXECUTE format('ALTER TABLE inventory_records DROP CONSTRAINT %I', c.conname);
    END LOOP;
END $$;

ALTER TABLE inventory_records
    ADD CONSTRAINT inventory_records_record_type_check CHECK (record_type IN ('bucket', 'pool', 'ancillary_cap')),
    ADD CONSTRAINT inventory_records_shape_check CHECK (
        (record_type = 'pool' AND attribute_combination IS NULL AND product_id IS NULL)
        OR (record_type = 'bucket' AND attribute_combination IS NOT NULL AND product_id IS NULL)
        OR (record_type = 'ancillary_cap' AND product_id IS NOT NULL AND attribute_combination IS NULL)
    ),
    ADD CONSTRAINT inventory_records_balance_check CHECK (blocked_seats + hold_seats + confirmed_seats <= total_capacity),
    -- Re-add the 0001 column-level non-negativity checks that the drop-all
    -- loop above also removed (they were unnamed column CHECKs).
    ADD CONSTRAINT inventory_records_non_negative_check CHECK (
        total_capacity >= 0 AND available_seats >= 0 AND hold_seats >= 0
        AND blocked_seats >= 0 AND confirmed_seats >= 0
    );

-- Unique key now includes product_id so multiple ancillary caps per
-- flight x cabin (one per ancillary product) do not collide.
DROP INDEX IF EXISTS inventory_records_record_key;
CREATE UNIQUE INDEX IF NOT EXISTS inventory_records_record_key
    ON inventory_records (flight_id, cabin, record_type,
                          COALESCE(CAST(attribute_combination AS text), ''), COALESCE(CAST(product_id AS text), ''));

CREATE UNIQUE INDEX IF NOT EXISTS inventory_records_ancillary_key
    ON inventory_records (flight_id, cabin, product_id)
    WHERE record_type = 'ancillary_cap';

CREATE INDEX IF NOT EXISTS inventory_records_product_idx ON inventory_records (product_id)
    WHERE product_id IS NOT NULL;

-- ---------------------------------------------------------------------------
-- 8. Guardrail scope: od_pair (DD-01; FR-GRD-11 / BR-19 — one autonomy model
--    for buckets + O&D limits; scope_ref = od_pairs.id)
-- ---------------------------------------------------------------------------
ALTER TABLE guardrail_configs DROP CONSTRAINT IF EXISTS guardrail_configs_scope_type_check;
ALTER TABLE guardrail_configs ADD CONSTRAINT guardrail_configs_scope_type_check CHECK (
    scope_type IN ('network', 'flight', 'cabin', 'bucket', 'od_pair')
);

-- ---------------------------------------------------------------------------
-- 9. Seat holds: offer linkage (AC-06/AC-07 — holds created by offer
--    acceptance are traceable back to the offer; consumed by N6)
-- ---------------------------------------------------------------------------
ALTER TABLE seat_holds ADD COLUMN IF NOT EXISTS offer_id UUID REFERENCES offers (id);
CREATE INDEX IF NOT EXISTS seat_holds_offer_idx ON seat_holds (offer_id) WHERE offer_id IS NOT NULL;

-- ---------------------------------------------------------------------------
-- 10. Notification records (Q17 — event-driven mock transports)
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS notification_records (
    id UUID PRIMARY KEY,
    event_subject TEXT NOT NULL,
    channel TEXT NOT NULL DEFAULT 'mock' CHECK (channel IN ('email', 'sms', 'push', 'mock')),
    recipient_type TEXT NOT NULL CHECK (recipient_type IN ('customer', 'staff')),
    recipient_ref UUID,
    subject TEXT NOT NULL,
    body JSONB NOT NULL DEFAULT '{}',
    status TEXT NOT NULL DEFAULT 'queued' CHECK (status IN ('queued', 'sent', 'failed', 'read')),
    correlation_id TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    sent_at TIMESTAMPTZ,
    read_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS notification_records_status_idx ON notification_records (status);
CREATE INDEX IF NOT EXISTS notification_records_created_idx ON notification_records (created_at);
CREATE INDEX IF NOT EXISTS notification_records_recipient_idx ON notification_records (recipient_type, recipient_ref);

-- ---------------------------------------------------------------------------
-- 11. Reconciliation records (Q16 — close-out + reconciliation report at
--     departure + buffer; per flight x cabin; consumed by N8)
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS reconciliation_records (
    id UUID PRIMARY KEY,
    flight_id UUID NOT NULL REFERENCES flights (id) ON DELETE CASCADE,
    cabin TEXT NOT NULL,
    total_capacity INTEGER NOT NULL CHECK (total_capacity >= 0),
    confirmed_seats INTEGER NOT NULL DEFAULT 0 CHECK (confirmed_seats >= 0),
    blocked_seats INTEGER NOT NULL DEFAULT 0 CHECK (blocked_seats >= 0),
    active_holds_at_close INTEGER NOT NULL DEFAULT 0 CHECK (active_holds_at_close >= 0),
    residual_released INTEGER NOT NULL DEFAULT 0 CHECK (residual_released >= 0),
    invariant_holds BOOLEAN NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'closed', 'reconciled', 'failed')),
    flight_departure_at TIMESTAMPTZ,
    closed_at TIMESTAMPTZ,
    reconciled_at TIMESTAMPTZ,
    notes JSONB NOT NULL DEFAULT '{}',
    UNIQUE (flight_id, cabin)
);

CREATE INDEX IF NOT EXISTS reconciliation_status_idx ON reconciliation_records (status);

-- ---------------------------------------------------------------------------
-- 12. Transactional outbox (DD-04 / NFR-14 — reliable event publishing;
--     DLQ is the NATS `dead.*` subject, not a table; consumed by N8)
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS outbox_events (
    id UUID PRIMARY KEY,
    aggregate_type TEXT NOT NULL,
    aggregate_id UUID NOT NULL,
    event_subject TEXT NOT NULL,
    event_type TEXT NOT NULL,
    payload JSONB NOT NULL,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    published_at TIMESTAMPTZ,
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT
);

CREATE INDEX IF NOT EXISTS outbox_unpublished_idx ON outbox_events (occurred_at)
    WHERE published_at IS NULL;
CREATE INDEX IF NOT EXISTS outbox_subject_idx ON outbox_events (event_subject);

-- ---------------------------------------------------------------------------
-- 13. Deterministic reference data (FR-PRT-08 attribute seed set, Q14 tax
--     schedule, starter catalog). Fixed UUID blocks, idempotent.
--     Seeded products start 'active' (Q19): seed reference data is
--     pre-approved fixture content, not user-workflow drafts.
--
--     UUID blocks (hex, documented):
--       attributes  00000000-0000-4000-8000-00000000a0NN
--       fares       00000000-0000-4000-8000-00000000f1NN
--       ancillary   00000000-0000-4000-8000-00000000b0NN
--       taxes       00000000-0000-4000-8000-00000000c0NN
-- ---------------------------------------------------------------------------

INSERT INTO attributes (id, name, data_type, allowed_values, is_inventory_relevant) VALUES
    ('00000000-0000-4000-8000-00000000a001', 'refundable', 'boolean', NULL, true),
    ('00000000-0000-4000-8000-00000000a002', 'fare_type', 'enum',
     '["value", "flex", "premium_flex", "business_flex"]'::jsonb, true),
    ('00000000-0000-4000-8000-00000000a003', 'changeable', 'boolean', NULL, false),
    ('00000000-0000-4000-8000-00000000a004', 'baggage_allowance', 'integer', NULL, false),
    ('00000000-0000-4000-8000-00000000a005', 'seat_selection', 'boolean', NULL, false),
    ('00000000-0000-4000-8000-00000000a006', 'priority_boarding', 'boolean', NULL, false),
    ('00000000-0000-4000-8000-00000000a007', 'lounge_access', 'boolean', NULL, false)
ON CONFLICT (id) DO NOTHING;

INSERT INTO products (id, code, name, category, description, attributes, base_price, currency, capacity_cap, lifecycle, version) VALUES
    ('00000000-0000-4000-8000-00000000f101', 'AX-ECON-VALUE', 'Economy Value', 'fare',
     'Basic economy: non-refundable, non-changeable',
     '{"fare_type": "value", "refundable": false, "changeable": false}'::jsonb,
     149.00, 'USD', NULL, 'active', 1),
    ('00000000-0000-4000-8000-00000000f102', 'AX-ECON-FLEX', 'Economy Flex', 'fare',
     'Refundable economy with changes allowed',
     '{"fare_type": "flex", "refundable": true, "changeable": true}'::jsonb,
     299.00, 'USD', NULL, 'active', 1),
    ('00000000-0000-4000-8000-00000000f103', 'AX-PREM-FLEX', 'Premium Economy Flex', 'fare',
     'Premium economy cabin, refundable flex fare',
     '{"fare_type": "premium_flex", "refundable": true, "changeable": true}'::jsonb,
     549.00, 'USD', NULL, 'active', 1),
    ('00000000-0000-4000-8000-00000000f104', 'AX-BIZ-FLEX', 'Business Flex', 'fare',
     'Business cabin, refundable flex fare',
     '{"fare_type": "business_flex", "refundable": true, "changeable": true}'::jsonb,
     1199.00, 'USD', NULL, 'active', 1),
    ('00000000-0000-4000-8000-00000000b001', 'AX-BAG-STD', 'Checked Bag', 'ancillary',
     'Standard checked baggage allowance',
     '{"baggage_allowance": 1}'::jsonb,
     35.00, 'USD', 40, 'active', 1),
    ('00000000-0000-4000-8000-00000000b002', 'AX-SEAT-STD', 'Seat Selection', 'ancillary',
     'Advance seat selection (seat categories only, D4)',
     '{"seat_selection": true}'::jsonb,
     25.00, 'USD', 60, 'active', 1),
    ('00000000-0000-4000-8000-00000000b003', 'AX-MEAL-STD', 'Meal', 'ancillary',
     'Prepared meal on flights over 2 hours',
     '{}'::jsonb,
     15.00, 'USD', 80, 'active', 1),
    ('00000000-0000-4000-8000-00000000b004', 'AX-LOUNGE-STD', 'Lounge Access', 'ancillary',
     'Airport lounge access at hub DEN',
     '{"lounge_access": true}'::jsonb,
     59.00, 'USD', 20, 'active', 1),
    ('00000000-0000-4000-8000-00000000b005', 'AX-WIFI-STD', 'Wi-Fi', 'ancillary',
     'In-flight Wi-Fi pass',
     '{}'::jsonb,
     9.99, 'USD', 100, 'active', 1)
ON CONFLICT (id) DO NOTHING;

-- Q14: seeded deterministic tax schedule (fixed per-segment fees + one
-- percentage component; domestic/international keyed)
INSERT INTO taxes_fees (id, code, name, geography, charge_type, amount) VALUES
    ('00000000-0000-4000-8000-00000000c001', 'US_SEC_FEE', 'US Security Fee', 'all', 'per_segment', 5.6000),
    ('00000000-0000-4000-8000-00000000c002', 'US_FUEL_SUR', 'US Fuel Surcharge', 'all', 'percentage', 8.0000),
    ('00000000-0000-4000-8000-00000000c003', 'US_INTL_DEP_TAX', 'US International Departure Tax', 'international', 'per_segment', 22.2000),
    ('00000000-0000-4000-8000-00000000c004', 'US_INTL_ARR_TAX', 'US International Arrival Tax', 'international', 'per_segment', 18.7000)
ON CONFLICT (id) DO NOTHING;

-- Anchor compatibility examples (DD-03): premium cabins do not carry the
-- economy-only value fare attributes; lounge access requires business/premium.
INSERT INTO attribute_compatibility (id, product_id, attribute_name, attribute_value, allowed_categories, allowed_product_codes) VALUES
    ('00000000-0000-4000-8000-00000000c101',
     '00000000-0000-4000-8000-00000000f101', 'fare_type', '"value"'::jsonb,
     '["ancillary"]'::jsonb, '["AX-BAG-STD", "AX-SEAT-STD", "AX-MEAL-STD", "AX-WIFI-STD"]'::jsonb),
    ('00000000-0000-4000-8000-00000000c102',
     '00000000-0000-4000-8000-00000000f104', 'fare_type', '"business_flex"'::jsonb,
     '["ancillary", "service"]'::jsonb, '["AX-BAG-STD", "AX-SEAT-STD", "AX-MEAL-STD", "AX-LOUNGE-STD", "AX-WIFI-STD"]'::jsonb)
ON CONFLICT (id) DO NOTHING;