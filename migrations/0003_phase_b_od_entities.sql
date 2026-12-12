-- Phase B Entities: O&D Control Layer
-- PRD §3.2.4, §5.2.10–5.2.11, §5.2.15, §14.4 D16/D17/D19

-- OD_Pair table (Origin-Destination pairs)
-- PRD §5.2.10
CREATE TABLE IF NOT EXISTS od_pairs (
    id UUID PRIMARY KEY,
    origin TEXT NOT NULL CHECK (origin ~ '^[A-Z]{3}$'),
    destination TEXT NOT NULL CHECK (destination ~ '^[A-Z]{3}$'),
    via_legs JSONB NOT NULL,
    is_active BOOLEAN NOT NULL DEFAULT true,
    version BIGINT NOT NULL DEFAULT 1,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by UUID
);

CREATE INDEX IF NOT EXISTS od_pairs_origin_dest_idx ON od_pairs (origin, destination);
CREATE INDEX IF NOT EXISTS od_pairs_active_idx ON od_pairs (is_active) WHERE is_active;

-- OD_Allocation table (allocation limits per OD pair × leg × cabin)
-- PRD §5.2.11, §3.2.4
CREATE TABLE IF NOT EXISTS od_allocations (
    id UUID PRIMARY KEY,
    od_pair_id UUID NOT NULL REFERENCES od_pairs (id) ON DELETE CASCADE,
    leg_id UUID NOT NULL REFERENCES flights (id) ON DELETE CASCADE,
    cabin TEXT NOT NULL,
    allocation_limit INTEGER NOT NULL CHECK (allocation_limit >= 0),
    nesting_rule JSONB NOT NULL DEFAULT '{}',
    effective_from TIMESTAMPTZ NOT NULL DEFAULT now(),
    effective_to TIMESTAMPTZ,
    updated_by UUID,
    version BIGINT NOT NULL DEFAULT 1,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS od_allocations_od_pair_idx ON od_allocations (od_pair_id);
CREATE INDEX IF NOT EXISTS od_allocations_leg_cabin_idx ON od_allocations (leg_id, cabin);
CREATE INDEX IF NOT EXISTS od_allocations_effective_idx ON od_allocations (effective_from, effective_to);
CREATE UNIQUE INDEX IF NOT EXISTS od_allocations_unique_idx
    ON od_allocations (od_pair_id, leg_id, cabin, effective_from);

-- OD_Forecast table (O&D demand forecasts - separate from leg forecasts)
-- PRD §5.2.15, §3.5.1
CREATE TABLE IF NOT EXISTS od_forecasts (
    id UUID PRIMARY KEY,
    od_pair_id UUID NOT NULL REFERENCES od_pairs (id) ON DELETE CASCADE,
    departure_date DATE NOT NULL,
    cabin TEXT NOT NULL,
    predicted_pax INTEGER NOT NULL CHECK (predicted_pax >= 0),
    confidence_lower NUMERIC(4, 3) CHECK (confidence_lower >= 0 AND confidence_lower <= 1),
    confidence_upper NUMERIC(4, 3) CHECK (confidence_upper >= 0 AND confidence_upper <= 1),
    model_version TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS od_forecasts_pair_date_idx ON od_forecasts (od_pair_id, departure_date);
CREATE INDEX IF NOT EXISTS od_forecasts_cabin_idx ON od_forecasts (cabin);
CREATE INDEX IF NOT EXISTS od_forecasts_model_idx ON od_forecasts (model_version);

-- Updated triggers for Phase B tables
DROP TRIGGER IF EXISTS update_od_pairs_updated_at ON od_pairs;
CREATE TRIGGER update_od_pairs_updated_at BEFORE UPDATE ON od_pairs FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

DROP TRIGGER IF EXISTS update_od_allocations_updated_at ON od_allocations;
CREATE TRIGGER update_od_allocations_updated_at BEFORE UPDATE ON od_allocations FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

DROP TRIGGER IF EXISTS update_od_forecasts_updated_at ON od_forecasts;
CREATE TRIGGER update_od_forecasts_updated_at BEFORE UPDATE ON od_forecasts FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();
