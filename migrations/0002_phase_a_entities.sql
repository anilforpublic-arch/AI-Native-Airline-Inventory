-- Phase A Entities: Product Catalog, Rules Engine, Offers, Orders, Forecasts
-- PRD §5.2, §3.1, §3.2.3, §3.3, §3.4

-- Products table
CREATE TABLE IF NOT EXISTS products (
    id UUID PRIMARY KEY,
    code TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    category TEXT NOT NULL CHECK (category IN ('fare', 'ancillary', 'bundle', 'service')),
    description TEXT,
    attributes JSONB NOT NULL DEFAULT '{}',
    base_price NUMERIC(12, 2) NOT NULL DEFAULT 0,
    currency TEXT NOT NULL DEFAULT 'USD' CHECK (currency ~ '^[A-Z]{3}$'),
    capacity_cap INTEGER CHECK (capacity_cap IS NULL OR capacity_cap >= 0),
    is_active BOOLEAN NOT NULL DEFAULT true,
    version BIGINT NOT NULL DEFAULT 1,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID
);

CREATE INDEX IF NOT EXISTS products_category_idx ON products (category);
CREATE INDEX IF NOT EXISTS products_active_idx ON products (is_active) WHERE is_active;

-- Attributes table (attribute definitions for catalog)
CREATE TABLE IF NOT EXISTS attributes (
    id UUID PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    data_type TEXT NOT NULL CHECK (data_type IN ('string', 'integer', 'decimal', 'boolean', 'enum')),
    allowed_values JSONB,
    is_inventory_relevant BOOLEAN NOT NULL DEFAULT false,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Unified Rules table (inventory + pricing domains)
-- PRD §3.2.3, §5.2.5, §14.4 D6/D7
CREATE TABLE IF NOT EXISTS rules (
    id UUID PRIMARY KEY,
    domain TEXT NOT NULL CHECK (domain IN ('inventory', 'pricing')),
    name TEXT NOT NULL,
    priority INTEGER NOT NULL DEFAULT 0,
    conditions JSONB NOT NULL DEFAULT '{}',
    actions JSONB NOT NULL DEFAULT '{}',
    scope TEXT NOT NULL CHECK (scope IN ('flight', 'route', 'network', 'od_pair', 'customer_segment')),
    effective_from TIMESTAMPTZ NOT NULL DEFAULT now(),
    effective_to TIMESTAMPTZ,
    is_active BOOLEAN NOT NULL DEFAULT true,
    version BIGINT NOT NULL DEFAULT 1,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID
);

CREATE INDEX IF NOT EXISTS rules_domain_idx ON rules (domain);
CREATE INDEX IF NOT EXISTS rules_scope_idx ON rules (scope);
CREATE INDEX IF NOT EXISTS rules_active_idx ON rules (is_active) WHERE is_active;
CREATE INDEX IF NOT EXISTS rules_effective_idx ON rules (effective_from, effective_to);
CREATE INDEX IF NOT EXISTS rules_priority_idx ON rules (priority DESC);

-- Rule JSON Schema validation table (for storing the schema version)
CREATE TABLE IF NOT EXISTS rule_schema_versions (
    id UUID PRIMARY KEY,
    domain TEXT NOT NULL CHECK (domain IN ('inventory', 'pricing')),
    schema JSONB NOT NULL,
    version TEXT NOT NULL,
    is_active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Offers table
-- PRD §3.3, §5.2.6
CREATE TABLE IF NOT EXISTS offers (
    id UUID PRIMARY KEY,
    offer_id TEXT NOT NULL UNIQUE,
    customer_id UUID,
    shopping_session_id UUID,
    total_price NUMERIC(12, 2) NOT NULL DEFAULT 0,
    currency TEXT NOT NULL DEFAULT 'USD' CHECK (currency ~ '^[A-Z]{3}$'),
    components JSONB NOT NULL DEFAULT '[]',
    validity_expires_at TIMESTAMPTZ NOT NULL,
    status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'active', 'accepted', 'expired', 'revoked')),
    ai_personalization_score NUMERIC(3, 2),
    version BIGINT NOT NULL DEFAULT 1,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS offers_customer_idx ON offers (customer_id);
CREATE INDEX IF NOT EXISTS offers_status_idx ON offers (status);
CREATE INDEX IF NOT EXISTS offers_validity_idx ON offers (validity_expires_at);
CREATE INDEX IF NOT EXISTS offers_session_idx ON offers (shopping_session_id);

-- Orders table
-- PRD §3.4, §5.2.7
CREATE TABLE IF NOT EXISTS orders (
    id UUID PRIMARY KEY,
    order_id TEXT NOT NULL UNIQUE,
    offer_id UUID REFERENCES offers (id),
    hold_id UUID,
    itinerary_legs JSONB NOT NULL DEFAULT '[]',
    customer_id UUID,
    total_amount NUMERIC(12, 2) NOT NULL DEFAULT 0,
    currency TEXT NOT NULL DEFAULT 'USD' CHECK (currency ~ '^[A-Z]{3}$'),
    status TEXT NOT NULL DEFAULT 'created' CHECK (status IN ('created', 'payment_authorized', 'ticketed', 'checked_in', 'boarded', 'flown', 'closed', 'cancelled', 'refunded', 'voided')),
    payment_status TEXT NOT NULL DEFAULT 'pending' CHECK (payment_status IN ('pending', 'authorized', 'paid', 'failed', 'refunded')),
    ticket_number TEXT,
    version BIGINT NOT NULL DEFAULT 1,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS orders_customer_idx ON orders (customer_id);
CREATE INDEX IF NOT EXISTS orders_status_idx ON orders (status);
CREATE INDEX IF NOT EXISTS orders_offer_idx ON orders (offer_id);
CREATE INDEX IF NOT EXISTS orders_hold_idx ON orders (hold_id);

-- Passengers table
-- PRD §5.2.8
CREATE TABLE IF NOT EXISTS passengers (
    id UUID PRIMARY KEY,
    order_id UUID NOT NULL REFERENCES orders (id) ON DELETE CASCADE,
    first_name TEXT NOT NULL,
    last_name TEXT NOT NULL,
    date_of_birth DATE,
    document_type TEXT CHECK (document_type IN ('passport', 'national_id', 'other')),
    document_number TEXT,
    nationality TEXT CHECK (nationality ~ '^[A-Z]{2}$'),
    loyalty_number TEXT,
    loyalty_tier TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS passengers_order_idx ON passengers (order_id);

-- Leg-level Forecasts table
-- PRD §3.5.1, §5.2.9
CREATE TABLE IF NOT EXISTS forecasts (
    id UUID PRIMARY KEY,
    flight_id UUID NOT NULL REFERENCES flights (id) ON DELETE CASCADE,
    forecast_date DATE NOT NULL,
    cabin TEXT NOT NULL,
    predicted_bookings INTEGER NOT NULL CHECK (predicted_bookings >= 0),
    predicted_load_factor NUMERIC(4, 3) CHECK (predicted_load_factor >= 0 AND predicted_load_factor <= 1),
    confidence_lower NUMERIC(4, 3) CHECK (confidence_lower >= 0 AND confidence_lower <= 1),
    confidence_upper NUMERIC(4, 3) CHECK (confidence_upper >= 0 AND confidence_upper <= 1),
    model_version TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS forecasts_flight_date_idx ON forecasts (flight_id, forecast_date);
CREATE INDEX IF NOT EXISTS forecasts_cabin_idx ON forecasts (cabin);
CREATE INDEX IF NOT EXISTS forecasts_model_idx ON forecasts (model_version);

-- AI Recommendations table
-- PRD §3.6, §5.2.14
CREATE TABLE IF NOT EXISTS ai_recommendations (
    id UUID PRIMARY KEY,
    scope JSONB NOT NULL,
    proposed_change JSONB NOT NULL,
    before_state JSONB NOT NULL,
    after_state JSONB NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'auto_applied', 'approved', 'rejected', 'rolled_back')),
    guardrail_checks JSONB NOT NULL DEFAULT '{}',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    applied_at TIMESTAMPTZ,
    applied_by UUID
);

CREATE INDEX IF NOT EXISTS ai_recommendations_status_idx ON ai_recommendations (status);
CREATE INDEX IF NOT EXISTS ai_recommendations_created_idx ON ai_recommendations (created_at);

-- Updated triggers for updated_at columns
CREATE OR REPLACE FUNCTION update_updated_at_column()
RETURNS TRIGGER AS $$
BEGIN
    NEW.updated_at = now();
    RETURN NEW;
END;
$$ language 'plpgsql';

DROP TRIGGER IF EXISTS update_products_updated_at ON products;
CREATE TRIGGER update_products_updated_at BEFORE UPDATE ON products FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

DROP TRIGGER IF EXISTS update_attributes_updated_at ON attributes;
CREATE TRIGGER update_attributes_updated_at BEFORE UPDATE ON attributes FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

DROP TRIGGER IF EXISTS update_rules_updated_at ON rules;
CREATE TRIGGER update_rules_updated_at BEFORE UPDATE ON rules FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

DROP TRIGGER IF EXISTS update_offers_updated_at ON offers;
CREATE TRIGGER update_offers_updated_at BEFORE UPDATE ON offers FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

DROP TRIGGER IF EXISTS update_orders_updated_at ON orders;
CREATE TRIGGER update_orders_updated_at BEFORE UPDATE ON orders FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

DROP TRIGGER IF EXISTS update_passengers_updated_at ON passengers;
CREATE TRIGGER update_passengers_updated_at BEFORE UPDATE ON passengers FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

DROP TRIGGER IF EXISTS update_forecasts_updated_at ON forecasts;
CREATE TRIGGER update_forecasts_updated_at BEFORE UPDATE ON forecasts FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

DROP TRIGGER IF EXISTS update_ai_recommendations_updated_at ON ai_recommendations;
CREATE TRIGGER update_ai_recommendations_updated_at BEFORE UPDATE ON ai_recommendations FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();
