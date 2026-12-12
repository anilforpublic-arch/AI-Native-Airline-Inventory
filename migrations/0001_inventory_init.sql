CREATE TABLE IF NOT EXISTS flights (
    id UUID PRIMARY KEY,
    flight_number TEXT NOT NULL,
    departure_date DATE NOT NULL,
    departure_airport TEXT NOT NULL,
    arrival_airport TEXT NOT NULL,
    departure_time TIME NOT NULL,
    arrival_time TIME NOT NULL,
    aircraft_type TEXT NOT NULL,
    total_seats JSONB NOT NULL,
    status TEXT NOT NULL DEFAULT 'scheduled'
        CHECK (status IN ('scheduled', 'active', 'completed', 'cancelled')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS inventory_records (
    id UUID PRIMARY KEY,
    flight_id UUID NOT NULL REFERENCES flights (id),
    cabin TEXT NOT NULL,
    record_type TEXT NOT NULL CHECK (record_type IN ('bucket', 'pool')),
    attribute_combination JSONB,
    total_capacity INTEGER NOT NULL CHECK (total_capacity >= 0),
    available_seats INTEGER NOT NULL CHECK (available_seats >= 0),
    hold_seats INTEGER NOT NULL DEFAULT 0 CHECK (hold_seats >= 0),
    blocked_seats INTEGER NOT NULL DEFAULT 0 CHECK (blocked_seats >= 0),
    confirmed_seats INTEGER NOT NULL DEFAULT 0 CHECK (confirmed_seats >= 0),
    version BIGINT NOT NULL DEFAULT 1,
    last_updated TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (
        (record_type = 'pool' AND attribute_combination IS NULL)
        OR (record_type = 'bucket' AND attribute_combination IS NOT NULL)
    ),
    CHECK (blocked_seats + hold_seats + confirmed_seats <= total_capacity)
);

CREATE UNIQUE INDEX IF NOT EXISTS inventory_records_record_key
    ON inventory_records (flight_id, cabin, record_type, COALESCE(attribute_combination::text, ''));

CREATE INDEX IF NOT EXISTS inventory_records_flight_cabin_idx ON inventory_records (flight_id, cabin);

CREATE TABLE IF NOT EXISTS seat_holds (
    id UUID PRIMARY KEY,
    seats INTEGER NOT NULL CHECK (seats > 0),
    status TEXT NOT NULL DEFAULT 'active'
        CHECK (status IN ('active', 'confirmed', 'expired', 'released')),
    expires_at TIMESTAMPTZ NOT NULL,
    created_by_order UUID,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS seat_holds_active_expiry_idx ON seat_holds (expires_at)
    WHERE status = 'active';

CREATE TABLE IF NOT EXISTS seat_hold_legs (
    hold_id UUID NOT NULL REFERENCES seat_holds (id) ON DELETE CASCADE,
    flight_id UUID NOT NULL REFERENCES flights (id),
    cabin TEXT NOT NULL,
    inventory_record_id UUID NOT NULL REFERENCES inventory_records (id),
    seats INTEGER NOT NULL CHECK (seats > 0),
    PRIMARY KEY (hold_id, flight_id, inventory_record_id)
);

CREATE TABLE IF NOT EXISTS guardrail_configs (
    id UUID PRIMARY KEY,
    scope_type TEXT NOT NULL
        CHECK (scope_type IN ('network', 'flight', 'cabin', 'bucket')),
    scope_ref UUID,
    capacity_cap_pct INTEGER NOT NULL CHECK (capacity_cap_pct BETWEEN 0 AND 100),
    rate_limit_minutes INTEGER NOT NULL CHECK (rate_limit_minutes >= 0),
    lock_state TEXT NOT NULL DEFAULT 'unlocked'
        CHECK (lock_state IN ('unlocked', 'locked')),
    locked_by UUID,
    circuit_breaker_threshold JSONB,
    version BIGINT NOT NULL DEFAULT 1
);