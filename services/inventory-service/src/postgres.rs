use async_trait::async_trait;
use chrono::{DateTime, Duration, NaiveDate, NaiveTime, Utc};
use sqlx::types::Json;
use sqlx::{FromRow, PgPool};
use std::collections::{BTreeMap, HashMap};
use uuid::Uuid;

use inventory_core::{
    AttributeCombination, HoldLeg, HoldStatus, RecordSeed, RecordType, WorldState,
};

use crate::flights::{
    open_cabin_records, plan_capacity_change, validate_flight_create, violation_summary,
    CabinAdjustment, CabinCurrent, CapacityAction, EquipmentSwapData, FlightCreateData, FlightData,
    FlightListQuery, FlightPage, SwapOutcome,
};
use crate::forecasts::{
    earliest_as_of, generate_baseline_forecasts, ForecastData, ForecastListQuery, ForecastPage,
    OdForecastData, OdForecastListQuery, OdForecastPage, OdPairData, MODEL_VERSION,
};
use crate::recommendations::{
    AIRecommendation, AIRecommendationPage, GuardrailCheck, RecommendationListQuery,
    RecommendationRequest, RecommendationStatus,
};
use crate::store::{
    default_guardrails, demo_bucket_specs, demo_cabin_totals, demo_flight_seeds, seed_record_id,
    AncillaryCapData, AncillaryConsumeRequest, AvailabilityLegRecord, AvailabilityLegSpec,
    AvailabilityResult, GuardrailRecord, HoldLegRecord, HoldRecord, HoldRequest, InventoryStore,
    RecordData, StoreError, DEMO_FLIGHT_ID, DEMO_GUARDRAIL_ID,
};

/// Migrations embedded at compile time and executed with advisory locking (DD-08).
/// Replaces the previous `split(';')` runner over 0001 alone; the full series
/// (0001–0005+) is idempotent (`IF NOT EXISTS`) and safe to run from any service.
/// Path is relative to this crate's Cargo.toml.
static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

#[derive(Debug, FromRow)]
struct RecordRow {
    id: Uuid,
    flight_id: Uuid,
    cabin: String,
    record_type: String,
    attribute_combination: Option<serde_json::Value>,
    total_capacity: i32,
    blocked_seats: i32,
    hold_seats: i32,
    confirmed_seats: i32,
    version: i64,
}

#[derive(Debug, FromRow)]
struct HoldRow {
    id: Uuid,
    seats: i32,
    status: String,
    expires_at: DateTime<Utc>,
    created_by_order: Option<Uuid>,
}

#[derive(Debug, FromRow)]
struct HoldLegRow {
    flight_id: Uuid,
    cabin: String,
    record_id: Uuid,
    seats: i32,
}

/// One per-cabin ancillary count cap row joined with its product code
/// (N3d / Q27=A). `record_type = 'ancillary_cap'`; never part of the seat
/// ledger. `confirmed_seats` doubles as the sold-units counter.
#[derive(Debug, FromRow)]
struct AncillaryCapRow {
    flight_id: Uuid,
    cabin: String,
    product_id: Uuid,
    product_code: String,
    total_capacity: i32,
    hold_seats: i32,
    blocked_seats: i32,
    confirmed_seats: i32,
    version: i64,
}

#[derive(Debug, Clone, Copy)]
struct RecordSnapshot {
    blocked: u32,
    holds: u32,
    confirmed: u32,
    version: u64,
}

/// Result of one `sweep_holds` reconciliation pass (N3c sweeper). Returned for
/// logging/metrics; the sweeper loop in `main` logs it at debug level.
#[derive(Debug, Clone, Copy, Default)]
pub struct SweepReport {
    /// Holds expired during the pass (mirrors cleared).
    pub expired: u32,
    /// Active holds re-mirrored into Redis after being found missing.
    pub re_mirrored: u32,
    /// Stale Redis keys deleted because their hold is no longer active.
    pub orphans_cleaned: u32,
}

fn parse_record_type(value: &str) -> Result<RecordType, StoreError> {
    match value {
        "bucket" => Ok(RecordType::Bucket),
        "pool" => Ok(RecordType::Pool),
        other => Err(StoreError::Internal(format!(
            "unknown record_type '{other}'"
        ))),
    }
}

fn parse_hold_status(value: &str) -> Result<HoldStatus, StoreError> {
    match value {
        "active" => Ok(HoldStatus::Active),
        "confirmed" => Ok(HoldStatus::Confirmed),
        "expired" => Ok(HoldStatus::Expired),
        "released" => Ok(HoldStatus::Released),
        other => Err(StoreError::Internal(format!(
            "unknown hold status '{other}'"
        ))),
    }
}

fn u32_of(value: i32) -> Result<u32, StoreError> {
    value
        .try_into()
        .map_err(|_| StoreError::Internal(format!("negative seat count {value}")))
}

fn u64_of(value: i64) -> Result<u64, StoreError> {
    value
        .try_into()
        .map_err(|_| StoreError::Internal(format!("negative version {value}")))
}

/// Parse a stored `attribute_combination` JSONB object into a typed map
/// (N3b). Values are kept exactly as stored (booleans stay booleans, enums stay
/// strings) so inventory matching compares natively against `products.attributes`
/// and the fixture seed. Replaces the old stringification shim, which forced
/// `"refundable": false` (fixture) and `"refundable": "false"` (demo) to agree
/// by lossy conversion.
fn parse_combination_object(
    value: &serde_json::Value,
) -> Result<BTreeMap<String, serde_json::Value>, StoreError> {
    let obj = value.as_object().ok_or_else(|| {
        StoreError::Internal("attribute_combination is not a JSON object".to_string())
    })?;
    Ok(obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
}

/// N2 — flights table row (0001 schema). `total_seats` is a JSONB object of
/// cabin -> seat count.
#[derive(Debug, FromRow)]
struct FlightRow {
    id: Uuid,
    flight_number: String,
    departure_date: NaiveDate,
    departure_airport: String,
    arrival_airport: String,
    departure_time: NaiveTime,
    arrival_time: NaiveTime,
    aircraft_type: String,
    total_seats: serde_json::Value,
    status: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

const FLIGHT_COLUMNS: &str = "id, flight_number, departure_date, departure_airport, arrival_airport, departure_time, arrival_time, aircraft_type, total_seats, status, created_at, updated_at";

/// Leg forecast row (0002 `forecasts`; NUMERIC(4,3) fractions).
#[derive(Debug, FromRow)]
struct ForecastRow {
    id: Uuid,
    flight_id: Uuid,
    forecast_date: NaiveDate,
    cabin: String,
    predicted_bookings: i32,
    predicted_load_factor: Option<sqlx::types::BigDecimal>,
    confidence_lower: Option<sqlx::types::BigDecimal>,
    confidence_upper: Option<sqlx::types::BigDecimal>,
    model_version: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

/// O&D forecast row joined with its pair (0003 `od_forecasts` + `od_pairs`).
#[derive(Debug, FromRow)]
struct OdForecastRow {
    id: Uuid,
    od_pair_id: Uuid,
    origin: String,
    destination: String,
    departure_date: NaiveDate,
    cabin: String,
    predicted_pax: i32,
    confidence_lower: Option<sqlx::types::BigDecimal>,
    confidence_upper: Option<sqlx::types::BigDecimal>,
    model_version: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

fn forecast_from_row(row: &ForecastRow) -> Result<ForecastData, StoreError> {
    Ok(ForecastData {
        id: row.id,
        flight_id: row.flight_id,
        forecast_date: row.forecast_date,
        cabin: row.cabin.clone(),
        predicted_bookings: u32_of(row.predicted_bookings)?,
        predicted_load_factor: row
            .predicted_load_factor
            .as_ref()
            .map(|v| v.to_string().parse::<f64>().unwrap_or(0.0))
            .unwrap_or(0.0),
        confidence_lower: row
            .confidence_lower
            .as_ref()
            .map(|v| v.to_string().parse::<f64>().unwrap_or(0.0))
            .unwrap_or(0.0),
        confidence_upper: row
            .confidence_upper
            .as_ref()
            .map(|v| v.to_string().parse::<f64>().unwrap_or(0.0))
            .unwrap_or(0.0),
        model_version: row.model_version.clone(),
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

fn od_forecast_from_row(row: &OdForecastRow) -> Result<OdForecastData, StoreError> {
    Ok(OdForecastData {
        id: row.id,
        od_pair_id: row.od_pair_id,
        origin: row.origin.clone(),
        destination: row.destination.clone(),
        departure_date: row.departure_date,
        cabin: row.cabin.clone(),
        predicted_pax: u32_of(row.predicted_pax)?,
        confidence_lower: row
            .confidence_lower
            .as_ref()
            .map(|v| v.to_string().parse::<f64>().unwrap_or(0.0))
            .unwrap_or(0.0),
        confidence_upper: row
            .confidence_upper
            .as_ref()
            .map(|v| v.to_string().parse::<f64>().unwrap_or(0.0))
            .unwrap_or(0.0),
        model_version: row.model_version.clone(),
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

const FORECAST_COLUMNS: &str = "id, flight_id, forecast_date, cabin, predicted_bookings, predicted_load_factor, confidence_lower, confidence_upper, model_version, created_at, updated_at";

fn row_to_flight(row: &FlightRow) -> Result<FlightData, StoreError> {
    let obj = row.total_seats.as_object().ok_or_else(|| {
        StoreError::Internal(format!(
            "flight {} total_seats is not a JSON object",
            row.id
        ))
    })?;
    let mut total_seats = BTreeMap::new();
    for (cabin, value) in obj {
        let count = value.as_u64().ok_or_else(|| {
            StoreError::Internal(format!(
                "flight {} total_seats[{cabin}] is not a non-negative integer",
                row.id
            ))
        })?;
        total_seats.insert(cabin.clone(), count as u32);
    }
    Ok(FlightData {
        id: row.id,
        flight_number: row.flight_number.clone(),
        departure_date: row.departure_date,
        departure_airport: row.departure_airport.clone(),
        arrival_airport: row.arrival_airport.clone(),
        departure_time: row.departure_time,
        arrival_time: row.arrival_time,
        aircraft_type: row.aircraft_type.clone(),
        total_seats,
        status: row.status.clone(),
        created_at: row.created_at,
        updated_at: row.updated_at,
    })
}

/// Outbox write (DD-04). The row lands in the same transaction as the state
/// mutation, so it is atomic with the change; the NATS publisher that drains
/// `outbox_events` lands with N8. `aggregate_type` generalizes the helper beyond
/// flights — hold lifecycle events (`inventory.hold.*`, §8.4) use `'hold'`.
async fn emit_outbox_tx(
    tx: &mut sqlx::PgConnection,
    aggregate_type: &str,
    aggregate_id: Uuid,
    event_subject: &str,
    event_type: &str,
    payload: &serde_json::Value,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO outbox_events (id, aggregate_type, aggregate_id, event_subject, event_type, payload)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(Uuid::new_v4())
    .bind(aggregate_type)
    .bind(aggregate_id)
    .bind(event_subject)
    .bind(event_type)
    .bind(Json(payload.clone()))
    .execute(&mut *tx)
    .await
    .map_err(|e| StoreError::Internal(format!("outbox insert failed: {e}")))?;
    Ok(())
}

/// Serialize one diff field for an outbox payload with an explicit
/// `to_value` (works for every `Serialize` type the flights table carries —
/// chrono dates/times, strings, seat maps) instead of leaning on `json!`
/// expansion details for non-literal values.
fn outbox_value(
    value: &impl serde::Serialize,
    field: &str,
) -> Result<serde_json::Value, StoreError> {
    serde_json::to_value(value)
        .map_err(|e| StoreError::Internal(format!("serialize outbox field {field}: {e}")))
}

fn row_to_data(row: &RecordRow) -> Result<RecordData, StoreError> {
    let capacity = u32_of(row.total_capacity)?;
    let blocked = u32_of(row.blocked_seats)?;
    let holds = u32_of(row.hold_seats)?;
    let confirmed = u32_of(row.confirmed_seats)?;
    Ok(RecordData {
        cabin: row.cabin.clone(),
        id: row.id,
        record_type: parse_record_type(&row.record_type)?,
        combination: row
            .attribute_combination
            .as_ref()
            .map(parse_combination_object)
            .transpose()?,
        total_capacity: capacity,
        available_seats: capacity.saturating_sub(blocked + holds + confirmed),
        hold_seats: holds,
        blocked_seats: blocked,
        confirmed_seats: confirmed,
        version: u64_of(row.version)?,
    })
}

pub struct PostgresStore {
    pool: PgPool,
    /// Redis hold cache (Q5 / CON-05). `None` when `REDIS_URL` is unset or
    /// Redis is unreachable — holds then live in Postgres only (the durable
    /// source of truth) and the sweeper reconciles without a TTL mirror. All
    /// Redis operations are best-effort: a cache failure never fails a request.
    redis: Option<crate::redis::HoldCache>,
}

impl PostgresStore {
    /// Backwards-compatible constructor (no Redis). Used by tests that only
    /// need Postgres.
    pub async fn connect(url: &str) -> Result<Self, StoreError> {
        Self::connect_with_redis(url, None).await
    }

    /// Connect to Postgres and optionally attach the Redis hold cache. If
    /// `redis_url` is `Some` but Redis is unreachable, the service degrades
    /// gracefully to Postgres-only holds (logged as a warning) rather than
    /// failing to start (Q5: PG row is the durable record; Redis key is the
    /// live-expiry TTL mirror with a sweep-based reconciliation backstop).
    pub async fn connect_with_redis(
        url: &str,
        redis_url: Option<&str>,
    ) -> Result<Self, StoreError> {
        let pool = PgPool::connect(url)
            .await
            .map_err(|e| StoreError::Internal(format!("connect failed: {e}")))?;
        let redis = match redis_url {
            Some(rurl) => match crate::redis::HoldCache::connect(rurl).await {
                Ok(cache) => {
                    tracing::info!("Redis hold cache connected");
                    Some(cache)
                }
                Err(e) => {
                    tracing::warn!(
                        error = %e,
                        "Redis unavailable — serving holds from Postgres only (TTL cache disabled)"
                    );
                    None
                }
            },
            None => {
                tracing::info!("REDIS_URL unset — serving holds from Postgres only");
                None
            }
        };
        let store = Self { pool, redis };
        store.run_migrations().await?;
        store.seed().await?;
        // Deterministic Aurora Air seed network (fixtures/seed-network.json,
        // AC-22 stable ids). Idempotent: early-exits when already loaded.
        crate::seed::load_fixture_network(&store.pool).await?;
        // Baseline forecasts on EVERY connect (load_fixture_network early-
        // exits when already loaded, so generation must not live inside it).
        store.regenerate_forecasts().await?;
        Ok(store)
    }

    /// Returns the underlying connection pool (test hook for asserting outbox
    /// rows against `outbox_events`).
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    async fn run_migrations(&self) -> Result<(), StoreError> {
        MIGRATOR
            .run(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(format!("migration failed: {e}")))?;
        Ok(())
    }

    async fn seed(&self) -> Result<(), StoreError> {
        let totals = demo_cabin_totals();
        let total_seats = Json(serde_json::to_value(&totals).unwrap());
        for seed in demo_flight_seeds() {
            let flight_suffix = if seed.flight_id == DEMO_FLIGHT_ID {
                0x0101
            } else {
                0x0102
            };
            let departure = NaiveTime::parse_from_str(seed.departure_time, "%H:%M")
                .map_err(|e| StoreError::Internal(format!("bad seed time: {e}")))?;
            let arrival = NaiveTime::parse_from_str(seed.arrival_time, "%H:%M")
                .map_err(|e| StoreError::Internal(format!("bad seed time: {e}")))?;
            sqlx::query(
                "INSERT INTO flights (id, flight_number, departure_date, departure_airport, arrival_airport, departure_time, arrival_time, aircraft_type, total_seats, status)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, 'A321neo', $8, 'active')
                 ON CONFLICT (id) DO NOTHING",
            )
            .bind(seed.flight_id)
            .bind(seed.flight_number)
            .bind(NaiveDate::from_ymd_opt(2027, 1, 1).unwrap())
            .bind(seed.origin)
            .bind(seed.destination)
            .bind(departure)
            .bind(arrival)
            .bind(total_seats.clone())
            .execute(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(format!("seed flight failed: {e}")))?;

            for (cabin, entries) in demo_bucket_specs() {
                let cabin_idx: u8 = match cabin.as_str() {
                    "Y" => 1,
                    "W" => 2,
                    "C" => 3,
                    _ => 0,
                };
                for (combination, capacity, record_idx) in entries {
                    let is_pool = combination.0.is_empty();
                    let record_id = seed_record_id(flight_suffix, cabin_idx, record_idx);
                    let combination_json: Option<Json<serde_json::Value>> = if is_pool {
                        None
                    } else {
                        Some(Json(serde_json::to_value(&combination.0).unwrap()))
                    };
                    sqlx::query(
                        "INSERT INTO inventory_records (id, flight_id, cabin, record_type, attribute_combination, total_capacity, available_seats, hold_seats, blocked_seats, confirmed_seats, version)
                         VALUES ($1, $2, $3, $4, $5, $6, $6, 0, 0, 0, 1)
                         ON CONFLICT (id) DO NOTHING",
                    )
                    .bind(record_id)
                    .bind(seed.flight_id)
                    .bind(&cabin)
                    .bind(if is_pool { "pool" } else { "bucket" })
                    .bind(combination_json)
                    .bind(capacity as i32)
                    .execute(&self.pool)
                    .await
                    .map_err(|e| StoreError::Internal(format!("seed record failed: {e}")))?;
                }
            }
        }
        for guardrail in default_guardrails() {
            sqlx::query(
                "INSERT INTO guardrail_configs (id, scope_type, scope_ref, capacity_cap_pct, rate_limit_minutes, lock_state, locked_by, circuit_breaker_threshold)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                 ON CONFLICT (id) DO NOTHING",
            )
            .bind(guardrail.id.unwrap_or(DEMO_GUARDRAIL_ID))
            .bind(&guardrail.scope_type)
            .bind(guardrail.scope_ref)
            .bind(guardrail.capacity_cap_pct as i32)
            .bind(guardrail.rate_limit_minutes as i32)
            .bind(&guardrail.lock_state)
            .bind(guardrail.locked_by)
            .bind(Json(guardrail.circuit_breaker_threshold))
            .execute(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(format!("seed guardrail failed: {e}")))?;
        }
        // Open per-cabin ancillary caps for the demo flights (Q27=A: eager
        // opening). Caps come from the active ancillary products seeded by
        // migration 0006 (capacity_cap), so the demo and fixture networks stay
        // consistent with the products catalog.
        self.seed_ancillary_caps().await?;
        Ok(())
    }

    /// Open `ancillary_cap` records for the demo flights × cabins × active
    /// ancillary products (Q27=A per-cabin cap). Deterministic ids so re-seeding
    /// is idempotent (`ON CONFLICT DO NOTHING`); consumed units are never reset.
    async fn seed_ancillary_caps(&self) -> Result<(), StoreError> {
        #[derive(sqlx::FromRow)]
        struct AncillaryProduct {
            id: Uuid,
            capacity_cap: i32,
        }
        let products: Vec<AncillaryProduct> = sqlx::query_as(
            "SELECT id, capacity_cap FROM products
             WHERE category = 'ancillary' AND capacity_cap IS NOT NULL AND lifecycle = 'active'
             ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(format!("seed ancillary products failed: {e}")))?;

        for seed in demo_flight_seeds() {
            let flight_suffix = if seed.flight_id == DEMO_FLIGHT_ID {
                0x0101
            } else {
                0x0102
            };
            for (cabin_idx, cabin) in [(1u8, "Y"), (2, "W"), (3, "C")] {
                for (product_idx, product) in products.iter().enumerate() {
                    let cap = product.capacity_cap.max(0) as u32;
                    // record_idx 10..14 keeps ancillary ids distinct from the
                    // seat record ids (1..3) within the same flight × cabin.
                    let record_id =
                        seed_record_id(flight_suffix, cabin_idx, (10 + product_idx) as u8);
                    sqlx::query(
                        "INSERT INTO inventory_records (id, flight_id, cabin, record_type, attribute_combination, product_id, total_capacity, available_seats, hold_seats, blocked_seats, confirmed_seats, version)
                         VALUES ($1, $2, $3, 'ancillary_cap', NULL, $4, $5, $5, 0, 0, 0, 1)
                         ON CONFLICT (id) DO NOTHING",
                    )
                    .bind(record_id)
                    .bind(seed.flight_id)
                    .bind(cabin)
                    .bind(product.id)
                    .bind(cap as i32)
                    .execute(&self.pool)
                    .await
                    .map_err(|e| StoreError::Internal(format!("seed ancillary cap failed: {e}")))?;
                }
            }
        }
        Ok(())
    }

    async fn load_world(
        &self,
        tx: &mut sqlx::PgConnection,
        flight_ids: &[Uuid],
    ) -> Result<(WorldState, HashMap<Uuid, RecordSnapshot>), StoreError> {
        let existing: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM flights WHERE id = ANY($1)")
            .bind(flight_ids)
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        for flight_id in flight_ids {
            if !existing.contains(flight_id) {
                return Err(StoreError::FlightNotFound(*flight_id));
            }
        }
        // Seat holds allocate only seat records (bucket/pool). ancillary_cap
        // rows (record_type='ancillary_cap', DD-02 / Q27=A) are count limits on
        // sellable ancillaries, never seats — they are excluded from the World
        // State and BR-01 seat sums, and consumed separately via
        // `consume_ancillary` when ancillaries are sold. This filter is by
        // design, not a gap.
        let rows: Vec<RecordRow> = sqlx::query_as(
            "SELECT id, flight_id, cabin, record_type, attribute_combination, total_capacity, blocked_seats, hold_seats, confirmed_seats, version
             FROM inventory_records WHERE flight_id = ANY($1) AND record_type IN ('bucket', 'pool')
             ORDER BY flight_id, cabin, id FOR UPDATE",
        )
        .bind(flight_ids)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let mut snapshot = HashMap::new();
        let mut by_flight: BTreeMap<Uuid, BTreeMap<String, Vec<RecordRow>>> = BTreeMap::new();
        for row in rows {
            snapshot.insert(
                row.id,
                RecordSnapshot {
                    blocked: u32_of(row.blocked_seats)?,
                    holds: u32_of(row.hold_seats)?,
                    confirmed: u32_of(row.confirmed_seats)?,
                    version: u64_of(row.version)?,
                },
            );
            by_flight
                .entry(row.flight_id)
                .or_default()
                .entry(row.cabin.clone())
                .or_default()
                .push(row);
        }

        let mut world = WorldState::new();
        for (flight_id, cabins) in by_flight {
            let mut seed_map: BTreeMap<String, (u32, Vec<RecordSeed>)> = BTreeMap::new();
            for (cabin, cabin_rows) in &cabins {
                let cabin_total: u32 = cabin_rows
                    .iter()
                    .map(|r| u32_of(r.total_capacity).unwrap_or(0))
                    .sum();
                let mut seeds = Vec::new();
                for row in cabin_rows {
                    // Typed attribute values (N3b): stored JSONB is kept as-is
                    // (booleans stay booleans) so matching is native.
                    let combination: Option<BTreeMap<String, serde_json::Value>> = row
                        .attribute_combination
                        .as_ref()
                        .map(parse_combination_object)
                        .transpose()?;
                    seeds.push(RecordSeed {
                        id: row.id,
                        combination: combination.map(AttributeCombination),
                        capacity: u32_of(row.total_capacity)?,
                        blocked: u32_of(row.blocked_seats)?,
                        holds: u32_of(row.hold_seats)?,
                        confirmed: u32_of(row.confirmed_seats)?,
                        version: u64_of(row.version)?,
                    });
                }
                seed_map.insert(cabin.clone(), (cabin_total, seeds));
            }
            world
                .add_flight_from_seeds(flight_id, seed_map)
                .map_err(StoreError::from_inventory)?;
        }
        Ok((world, snapshot))
    }

    async fn write_back(
        &self,
        tx: &mut sqlx::PgConnection,
        world: &WorldState,
        snapshot: &HashMap<Uuid, RecordSnapshot>,
    ) -> Result<(), StoreError> {
        for flight in world.flights() {
            for ledger in flight.cabins.values() {
                for record in ledger.records() {
                    let before = snapshot.get(&record.id).ok_or_else(|| {
                        StoreError::Internal(format!("record {} not in snapshot", record.id))
                    })?;
                    if before.blocked == record.state.blocked
                        && before.holds == record.state.holds
                        && before.confirmed == record.state.confirmed
                    {
                        continue;
                    }
                    let available = record.state.capacity.saturating_sub(
                        record.state.blocked + record.state.holds + record.state.confirmed,
                    );
                    let result = sqlx::query(
                        "UPDATE inventory_records
                         SET hold_seats = $2, confirmed_seats = $3, blocked_seats = $4, available_seats = $5, version = version + 1, last_updated = now()
                         WHERE id = $1 AND version = $6",
                    )
                    .bind(record.id)
                    .bind(record.state.holds as i32)
                    .bind(record.state.confirmed as i32)
                    .bind(record.state.blocked as i32)
                    .bind(available as i32)
                    .bind(before.version as i64)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| StoreError::Internal(e.to_string()))?;
                    if result.rows_affected() != 1 {
                        return Err(StoreError::Internal(format!(
                            "version conflict on record {}",
                            record.id
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    /// Release every active hold whose `expires_at` has passed, returning the
    /// expired ids so the caller can clear their Redis mirrors (Q5). Emits
    /// `inventory.hold.expired` (§8.4 / AC-06) atomically with the state change.
    async fn expire_due_tx(
        &self,
        tx: &mut sqlx::PgConnection,
        now: DateTime<Utc>,
    ) -> Result<Vec<Uuid>, StoreError> {
        let expired: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM seat_holds WHERE status = 'active' AND expires_at <= $1 ORDER BY id FOR UPDATE",
        )
        .bind(now)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        if expired.is_empty() {
            return Ok(Vec::new());
        }
        let legs: Vec<HoldLegRow> = sqlx::query_as(
            "SELECT flight_id, cabin, inventory_record_id AS record_id, seats
             FROM seat_hold_legs WHERE hold_id = ANY($1)",
        )
        .bind(&expired)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let mut flight_ids: Vec<Uuid> = legs.iter().map(|l| l.flight_id).collect();
        flight_ids.sort();
        flight_ids.dedup();
        let (mut world, snapshot) = self.load_world(tx, &flight_ids).await?;

        let mut groups: BTreeMap<(Uuid, String), Vec<HoldLeg>> = BTreeMap::new();
        for leg in &legs {
            groups
                .entry((leg.flight_id, leg.cabin.clone()))
                .or_default()
                .push(HoldLeg {
                    flight_id: leg.flight_id,
                    cabin: leg.cabin.clone(),
                    record_id: leg.record_id,
                    seats: u32_of(leg.seats)?,
                });
        }
        for ((flight_id, cabin), hold_legs) in &groups {
            let ledger = world
                .flight_mut(&flight_id)
                .and_then(|flight| flight.cabins.get_mut(cabin.as_str()))
                .ok_or_else(|| {
                    StoreError::Internal(format!("missing ledger {flight_id}/{cabin}"))
                })?;
            ledger
                .release_hold(&hold_legs)
                .map_err(StoreError::from_inventory)?;
        }
        self.write_back(tx, &world, &snapshot).await?;

        // §8.4 `inventory.seat.released` {flight_id, cabin, seats, timestamp}
        // — one per released leg, atomic with the expired-hold release.
        for hold_legs in groups.values() {
            for leg in hold_legs {
                let payload = serde_json::json!({
                    "flight_id": leg.flight_id.to_string(),
                    "cabin": leg.cabin,
                    "seats": leg.seats,
                    "timestamp": outbox_value(&now, "timestamp")?,
                });
                emit_outbox_tx(
                    tx,
                    "inventory",
                    leg.flight_id,
                    "inventory.seat.released",
                    "seat.released",
                    &payload,
                )
                .await?;
            }
        }

        sqlx::query("UPDATE seat_holds SET status = 'expired' WHERE id = ANY($1)")
            .bind(&expired)
            .execute(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        // §8.4 `inventory.hold.expired` {hold_id, timestamp} — one per hold, in
        // the same transaction as the release.
        for hold_id in &expired {
            let payload = serde_json::json!({
                "hold_id": hold_id.to_string(),
                "timestamp": outbox_value(&now, "timestamp")?,
            });
            emit_outbox_tx(
                tx,
                "hold",
                *hold_id,
                "inventory.hold.expired",
                "hold.expired",
                &payload,
            )
            .await?;
        }
        Ok(expired)
    }

    pub async fn expire_due(&self, now: DateTime<Utc>) -> Result<(), StoreError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        let expired = self.expire_due_tx(&mut tx, now).await?;
        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        // Clear Redis mirrors for the holds we just expired (best-effort; PG is
        // the source of truth and the sweep reconciles any misses).
        if !expired.is_empty() {
            if let Some(cache) = &self.redis {
                for hold_id in expired {
                    if let Err(e) = cache.clear(hold_id).await {
                        tracing::warn!(hold_id = %hold_id, error = %e, "redis hold clear failed");
                    }
                }
            }
        }
        Ok(())
    }

    async fn hold_record(&self, hold_id: Uuid) -> Result<Option<HoldRecord>, StoreError> {
        let row: Option<HoldRow> = sqlx::query_as(
            "SELECT id, seats, status, expires_at, created_by_order FROM seat_holds WHERE id = $1",
        )
        .bind(hold_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        let Some(row) = row else { return Ok(None) };
        let legs: Vec<HoldLegRow> = sqlx::query_as(
            "SELECT flight_id, cabin, inventory_record_id AS record_id, seats
             FROM seat_hold_legs WHERE hold_id = $1 ORDER BY flight_id",
        )
        .bind(hold_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        Ok(Some(HoldRecord {
            id: row.id,
            legs: legs
                .iter()
                .map(|l| HoldLegRecord {
                    flight_id: l.flight_id,
                    cabin: l.cabin.clone(),
                    record_id: l.record_id,
                    seats: u32_of(l.seats).unwrap_or(0),
                })
                .collect(),
            seats: u32_of(row.seats)?,
            status: parse_hold_status(&row.status)?,
            expires_at: row.expires_at,
            created_by_order: row.created_by_order,
        }))
    }

    // -- N2: flight management helpers -------------------------------------

    /// Lock a flight row for update; 404 when missing.
    async fn lock_flight_row(
        &self,
        tx: &mut sqlx::PgConnection,
        flight_id: Uuid,
    ) -> Result<FlightRow, StoreError> {
        let row: Option<FlightRow> = sqlx::query_as(&format!(
            "SELECT {FLIGHT_COLUMNS} FROM flights WHERE id = $1 FOR UPDATE"
        ))
        .bind(flight_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        row.ok_or(StoreError::FlightNotFound(flight_id))
    }

    /// Per-cabin snapshot of the flight's seat records (row-locked), the DB
    /// counterpart of `flights::cabin_current_of`.
    async fn cabin_current_tx(
        &self,
        tx: &mut sqlx::PgConnection,
        flight_id: Uuid,
    ) -> Result<Vec<CabinCurrent>, StoreError> {
        // N3d/Q27=A: ancillary_cap rows are excluded from every seat-math
        // query (they count ancillary units, not seats — DD-02); pinned by
        // the store-conformance ancillary tests.
        let rows: Vec<RecordRow> = sqlx::query_as(
            "SELECT id, flight_id, cabin, record_type, attribute_combination, total_capacity, blocked_seats, hold_seats, confirmed_seats, version
             FROM inventory_records WHERE flight_id = $1 AND record_type IN ('bucket', 'pool')
             ORDER BY cabin, id FOR UPDATE",
        )
        .bind(flight_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        #[derive(Default)]
        struct Accumulator {
            bucket_sum: u32,
            pool_capacity: u32,
            pool_committed: u32,
            committed: u32,
        }
        let mut by_cabin: BTreeMap<String, Accumulator> = BTreeMap::new();
        for row in &rows {
            let entry = by_cabin.entry(row.cabin.clone()).or_default();
            let committed =
                u32_of(row.blocked_seats)? + u32_of(row.hold_seats)? + u32_of(row.confirmed_seats)?;
            entry.committed += committed;
            if row.record_type == "pool" {
                entry.pool_capacity += u32_of(row.total_capacity)?;
                entry.pool_committed += committed;
            } else {
                entry.bucket_sum += u32_of(row.total_capacity)?;
            }
        }
        Ok(by_cabin
            .into_iter()
            .map(|(cabin, acc)| CabinCurrent {
                cabin,
                bucket_sum: acc.bucket_sum,
                pool_capacity: acc.pool_capacity,
                pool_committed: acc.pool_committed,
                committed: acc.committed,
            })
            .collect())
    }

    /// Insert the Model C opening layout (buckets + pool) for one cabin.
    async fn open_cabin_records_tx(
        &self,
        tx: &mut sqlx::PgConnection,
        flight_id: Uuid,
        cabin: &str,
        cabin_total: u32,
    ) -> Result<(), StoreError> {
        for record in open_cabin_records(cabin, cabin_total) {
            let combination_json: Option<Json<serde_json::Value>> = record
                .combination
                .as_ref()
                .map(|combination| Json(serde_json::to_value(combination).unwrap()));
            sqlx::query(
                "INSERT INTO inventory_records (id, flight_id, cabin, record_type, attribute_combination, total_capacity, available_seats, hold_seats, blocked_seats, confirmed_seats, version)
                 VALUES ($1, $2, $3, $4, $5, $6, $6, 0, 0, 0, 1)",
            )
            .bind(Uuid::new_v4())
            .bind(flight_id)
            .bind(cabin)
            .bind(if record.is_pool { "pool" } else { "bucket" })
            .bind(combination_json)
            .bind(record.capacity as i32)
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                StoreError::Internal(format!(
                    "open {cabin} inventory record failed: {e}"
                ))
            })?;
        }
        Ok(())
    }

    /// Apply a feasible capacity-change plan (from `plan_capacity_change`).
    /// The pool absorbs the delta so `Σ buckets + pool == new cabin_total`
    /// (BR-01); committed seats were already validated by the planner.
    async fn apply_adjustments_tx(
        &self,
        tx: &mut sqlx::PgConnection,
        flight_id: Uuid,
        adjustments: &[CabinAdjustment],
    ) -> Result<(), StoreError> {
        for adjustment in adjustments {
            match &adjustment.action {
                CapacityAction::AdjustPool(new_pool) => {
                    let result = sqlx::query(
                        "UPDATE inventory_records
                         SET total_capacity = $2,
                             available_seats = $2 - (blocked_seats + hold_seats + confirmed_seats),
                             version = version + 1,
                             last_updated = now()
                         WHERE flight_id = $1 AND cabin = $3 AND record_type = 'pool'",
                    )
                    .bind(flight_id)
                    .bind(*new_pool as i32)
                    .bind(&adjustment.cabin)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| StoreError::Internal(e.to_string()))?;
                    if result.rows_affected() != 1 {
                        return Err(StoreError::Internal(format!(
                            "expected exactly one pool record for flight {flight_id} cabin {}",
                            adjustment.cabin
                        )));
                    }
                }
                CapacityAction::OpenCabin(cabin_total) => {
                    self.open_cabin_records_tx(tx, flight_id, &adjustment.cabin, *cabin_total)
                        .await?;
                }
                CapacityAction::RemoveCabin => {
                    // Planned only when the cabin has no buckets and nothing
                    // committed (planner rule), so deleting is lossless.
                    sqlx::query(
                        "DELETE FROM inventory_records WHERE flight_id = $1 AND cabin = $2",
                    )
                    .bind(flight_id)
                    .bind(&adjustment.cabin)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| StoreError::Internal(e.to_string()))?;
                }
            }
        }
        Ok(())
    }
}

#[async_trait]
impl InventoryStore for PostgresStore {
    async fn availability(
        &self,
        itinerary: &[AvailabilityLegSpec],
    ) -> Result<AvailabilityResult, StoreError> {
        self.expire_due(Utc::now()).await?;
        let flight_ids: Vec<Uuid> = itinerary.iter().map(|s| s.flight_id).collect();
        let existing: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM flights WHERE id = ANY($1)")
            .bind(&flight_ids)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        for flight_id in &flight_ids {
            if !existing.contains(flight_id) {
                return Err(StoreError::FlightNotFound(*flight_id));
            }
        }
        // N3d/Q27=A: availability sums seat records only; ancillary_cap rows
        // are excluded (they count ancillary units, not seats — DD-02).
        let rows: Vec<RecordRow> = sqlx::query_as(
            "SELECT id, flight_id, cabin, record_type, attribute_combination, total_capacity, blocked_seats, hold_seats, confirmed_seats, version
             FROM inventory_records WHERE flight_id = ANY($1) AND record_type IN ('bucket', 'pool')
             ORDER BY flight_id, cabin, id",
        )
        .bind(&flight_ids)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let mut by_flight: BTreeMap<Uuid, Vec<RecordData>> = BTreeMap::new();
        for row in &rows {
            by_flight
                .entry(row.flight_id)
                .or_default()
                .push(row_to_data(row)?);
        }
        let mut legs = Vec::new();
        let mut itinerary_available: Option<u32> = None;
        for spec in itinerary {
            let records = by_flight.get(&spec.flight_id).cloned().unwrap_or_default();
            let leg_available = match &spec.cabin {
                Some(cabin) => {
                    let cabin_records: Vec<&RecordData> =
                        records.iter().filter(|r| &r.cabin == cabin).collect();
                    if cabin_records.is_empty() {
                        return Err(StoreError::CabinNotFound {
                            cabin: cabin.clone(),
                            flight_id: spec.flight_id,
                        });
                    }
                    cabin_records.iter().map(|r| r.available_seats).sum::<u32>()
                }
                None => records.iter().map(|r| r.available_seats).sum::<u32>(),
            };
            itinerary_available =
                Some(itinerary_available.map_or(leg_available, |m| m.min(leg_available)));
            legs.push(AvailabilityLegRecord {
                flight_id: spec.flight_id,
                records,
            });
        }
        Ok(AvailabilityResult {
            legs,
            itinerary_available: itinerary_available.unwrap_or(0),
        })
    }

    async fn create_hold(&self, req: HoldRequest) -> Result<HoldRecord, StoreError> {
        if req.legs.is_empty() || req.seats == 0 {
            return Err(StoreError::Invalid(
                "legs and seats must be positive".to_string(),
            ));
        }
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        let now = Utc::now();
        self.expire_due_tx(&mut tx, now).await?;

        let flight_ids: Vec<Uuid> = req.legs.iter().map(|l| l.flight_id).collect();
        let (mut world, snapshot) = self.load_world(&mut tx, &flight_ids).await?;
        for leg in &req.legs {
            let flight = world
                .flight(&leg.flight_id)
                .ok_or(StoreError::FlightNotFound(leg.flight_id))?;
            if !flight.cabins.contains_key(&leg.cabin) {
                return Err(StoreError::CabinNotFound {
                    cabin: leg.cabin.clone(),
                    flight_id: leg.flight_id,
                });
            }
        }
        let leg_requests: Vec<inventory_core::LegRequest> = req
            .legs
            .iter()
            .map(|leg| inventory_core::LegRequest {
                flight_id: leg.flight_id,
                cabin: leg.cabin.clone(),
                combination: AttributeCombination(leg.attributes.clone()),
                seats: req.seats,
            })
            .collect();
        let plan = world
            .plan_hold(&leg_requests)
            .map_err(StoreError::from_inventory)?;
        let hold = world
            .commit_hold(plan, req.seats, now, req.ttl_minutes, req.offer_id)
            .map_err(StoreError::from_inventory)?;

        self.write_back(&mut tx, &world, &snapshot).await?;

        sqlx::query(
            "INSERT INTO seat_holds (id, seats, status, expires_at, created_by_order)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(hold.id)
        .bind(hold.seats as i32)
        .bind(hold.status.as_str())
        .bind(hold.expires_at)
        .bind(hold.created_by_order)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        for leg in &hold.legs {
            sqlx::query(
                "INSERT INTO seat_hold_legs (hold_id, flight_id, cabin, inventory_record_id, seats)
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(hold.id)
            .bind(leg.flight_id)
            .bind(&leg.cabin)
            .bind(leg.record_id)
            .bind(leg.seats as i32)
            .execute(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        }

        // §8.4 `inventory.hold.created` {hold_id, flight_ids, cabin, seats,
        // expires_at, timestamp} — atomic with the hold write. `cabin` is the
        // single cabin for single-cabin holds (the common case) and `null` for
        // multi-cabin itineraries, which also carry the full `cabins` list.
        let mut flight_id_strs: Vec<String> =
            hold.legs.iter().map(|l| l.flight_id.to_string()).collect();
        flight_id_strs.sort();
        flight_id_strs.dedup();
        let mut cabin_strs: Vec<String> = hold.legs.iter().map(|l| l.cabin.clone()).collect();
        cabin_strs.sort();
        cabin_strs.dedup();
        let created_payload = serde_json::json!({
            "hold_id": hold.id.to_string(),
            "flight_ids": flight_id_strs,
            "cabin": if cabin_strs.len() == 1 {
                serde_json::Value::String(cabin_strs[0].clone())
            } else {
                serde_json::Value::Null
            },
            "cabins": cabin_strs,
            "seats": hold.seats,
            "expires_at": outbox_value(&hold.expires_at, "expires_at")?,
            "timestamp": outbox_value(&now, "timestamp")?,
        });
        emit_outbox_tx(
            &mut tx,
            "hold",
            hold.id,
            "inventory.hold.created",
            "hold.created",
            &created_payload,
        )
        .await?;

        // §8.4 `inventory.seat.allocated` {flight_id, cabin, seats, timestamp}
        // — one per hold leg, atomic with the hold write.
        for leg in &hold.legs {
            let payload = serde_json::json!({
                "flight_id": leg.flight_id.to_string(),
                "cabin": leg.cabin,
                "seats": leg.seats,
                "timestamp": outbox_value(&now, "timestamp")?,
            });
            emit_outbox_tx(
                &mut tx,
                "inventory",
                leg.flight_id,
                "inventory.seat.allocated",
                "seat.allocated",
                &payload,
            )
            .await?;
        }

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let record = HoldRecord {
            id: hold.id,
            legs: hold
                .legs
                .iter()
                .map(|l| HoldLegRecord {
                    flight_id: l.flight_id,
                    cabin: l.cabin.clone(),
                    record_id: l.record_id,
                    seats: l.seats,
                })
                .collect(),
            seats: hold.seats,
            status: hold.status,
            expires_at: hold.expires_at,
            created_by_order: hold.created_by_order,
        };

        // Q5: mirror the active hold into Redis with its remaining TTL. The PG
        // row is already committed (source of truth); a mirror failure is a
        // warning, never a request failure — the sweep re-mirrors if needed.
        if let Some(cache) = &self.redis {
            if let Err(e) = cache.mirror(&record).await {
                tracing::warn!(
                    hold_id = %record.id,
                    error = %e,
                    "redis hold mirror failed (PG is authoritative)"
                );
            }
        }
        Ok(record)
    }

    async fn get_hold(&self, hold_id: Uuid) -> Result<Option<HoldRecord>, StoreError> {
        self.expire_due(Utc::now()).await?;
        self.hold_record(hold_id).await
    }

    async fn list_holds(&self, status: Option<&str>) -> Result<Vec<HoldRecord>, StoreError> {
        self.expire_due(Utc::now()).await?;
        let rows: Vec<HoldRow> = sqlx::query_as(
            "SELECT id, seats, status, expires_at, created_by_order FROM seat_holds
             WHERE ($1::text IS NULL OR status = $1)
             ORDER BY expires_at",
        )
        .bind(status.map(|s| s.to_string()))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        let mut holds = Vec::new();
        for row in rows {
            if let Some(record) = self.hold_record(row.id).await? {
                holds.push(record);
            }
        }
        Ok(holds)
    }

    /// FR-HLD-07 / AC-07: promote an active hold to confirmed. The seat
    /// allocation moves from `hold_seats` to `confirmed_seats` on each leg's
    /// record; the hold row flips to `confirmed` and (optionally) links the
    /// confirming order. 409 `HoldNotActive` when the hold is not active.
    async fn confirm_hold(
        &self,
        hold_id: Uuid,
        order_id: Option<Uuid>,
    ) -> Result<HoldRecord, StoreError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        let now = Utc::now();
        let expired = self.expire_due_tx(&mut tx, now).await?;

        let row: Option<HoldRow> = sqlx::query_as(
            "SELECT id, seats, status, expires_at, created_by_order FROM seat_holds WHERE id = $1 FOR UPDATE",
        )
        .bind(hold_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        let Some(row) = row else {
            return Err(StoreError::HoldNotFound(hold_id));
        };
        if row.status != "active" {
            return Err(StoreError::HoldNotActive {
                id: hold_id,
                status: row.status.clone(),
            });
        }

        let legs: Vec<HoldLegRow> = sqlx::query_as(
            "SELECT flight_id, cabin, inventory_record_id AS record_id, seats
             FROM seat_hold_legs WHERE hold_id = $1 ORDER BY flight_id",
        )
        .bind(hold_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let mut flight_ids: Vec<Uuid> = legs.iter().map(|l| l.flight_id).collect();
        flight_ids.sort();
        flight_ids.dedup();
        let (mut world, snapshot) = self.load_world(&mut tx, &flight_ids).await?;
        let mut groups: BTreeMap<(Uuid, String), Vec<HoldLeg>> = BTreeMap::new();
        for leg in &legs {
            groups
                .entry((leg.flight_id, leg.cabin.clone()))
                .or_default()
                .push(HoldLeg {
                    flight_id: leg.flight_id,
                    cabin: leg.cabin.clone(),
                    record_id: leg.record_id,
                    seats: u32_of(leg.seats)?,
                });
        }
        for ((flight_id, cabin), hold_legs) in groups {
            let ledger = world
                .flight_mut(&flight_id)
                .and_then(|flight| flight.cabins.get_mut(&cabin))
                .ok_or_else(|| {
                    StoreError::Internal(format!("missing ledger {flight_id}/{cabin}"))
                })?;
            ledger
                .confirm_hold(&hold_legs)
                .map_err(StoreError::from_inventory)?;
        }
        self.write_back(&mut tx, &world, &snapshot).await?;

        sqlx::query(
            "UPDATE seat_holds SET status = 'confirmed',
                    created_by_order = COALESCE($2, created_by_order),
                    last_updated = now()
             WHERE id = $1",
        )
        .bind(hold_id)
        .bind(order_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        // §8.4 `inventory.hold.confirmed` {hold_id, order_id, timestamp}.
        let payload = serde_json::json!({
            "hold_id": hold_id.to_string(),
            "order_id": order_id.map(|o| o.to_string()),
            "timestamp": outbox_value(&now, "timestamp")?,
        });
        emit_outbox_tx(
            &mut tx,
            "hold",
            hold_id,
            "inventory.hold.confirmed",
            "hold.confirmed",
            &payload,
        )
        .await?;

        // §8.4 `inventory.seat.allocated` {flight_id, cabin, seats, timestamp}
        // — one per confirmed leg, atomic with the hold→confirm write.
        for leg in &legs {
            let payload = serde_json::json!({
                "flight_id": leg.flight_id.to_string(),
                "cabin": leg.cabin,
                "seats": u32_of(leg.seats)?,
                "timestamp": outbox_value(&now, "timestamp")?,
            });
            emit_outbox_tx(
                &mut tx,
                "inventory",
                leg.flight_id,
                "inventory.seat.allocated",
                "seat.allocated",
                &payload,
            )
            .await?;
        }

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        self.clear_redis_best_effort(&expired, &[hold_id]).await;

        Ok(HoldRecord {
            id: hold_id,
            legs: legs
                .iter()
                .map(|l| HoldLegRecord {
                    flight_id: l.flight_id,
                    cabin: l.cabin.clone(),
                    record_id: l.record_id,
                    seats: u32_of(l.seats).unwrap_or(0),
                })
                .collect(),
            seats: u32_of(row.seats)?,
            status: HoldStatus::Confirmed,
            expires_at: row.expires_at,
            created_by_order: order_id.or(row.created_by_order),
        })
    }

    /// FR-HLD-07 / EC-03: release an active hold back to sellable inventory.
    /// 409 `HoldNotActive` when the hold is not active. No outbox event (§8.4
    /// defines no hold-released subject; seat.released is the order-cancel path).
    async fn release_hold(&self, hold_id: Uuid) -> Result<HoldRecord, StoreError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        let now = Utc::now();
        let expired = self.expire_due_tx(&mut tx, now).await?;

        let row: Option<HoldRow> = sqlx::query_as(
            "SELECT id, seats, status, expires_at, created_by_order FROM seat_holds WHERE id = $1 FOR UPDATE",
        )
        .bind(hold_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        let Some(row) = row else {
            return Err(StoreError::HoldNotFound(hold_id));
        };
        if row.status != "active" {
            return Err(StoreError::HoldNotActive {
                id: hold_id,
                status: row.status.clone(),
            });
        }

        let legs: Vec<HoldLegRow> = sqlx::query_as(
            "SELECT flight_id, cabin, inventory_record_id AS record_id, seats
             FROM seat_hold_legs WHERE hold_id = $1 ORDER BY flight_id",
        )
        .bind(hold_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let mut flight_ids: Vec<Uuid> = legs.iter().map(|l| l.flight_id).collect();
        flight_ids.sort();
        flight_ids.dedup();
        let (mut world, snapshot) = self.load_world(&mut tx, &flight_ids).await?;
        let mut groups: BTreeMap<(Uuid, String), Vec<HoldLeg>> = BTreeMap::new();
        for leg in &legs {
            groups
                .entry((leg.flight_id, leg.cabin.clone()))
                .or_default()
                .push(HoldLeg {
                    flight_id: leg.flight_id,
                    cabin: leg.cabin.clone(),
                    record_id: leg.record_id,
                    seats: u32_of(leg.seats)?,
                });
        }
        for ((flight_id, cabin), hold_legs) in groups {
            let ledger = world
                .flight_mut(&flight_id)
                .and_then(|flight| flight.cabins.get_mut(&cabin))
                .ok_or_else(|| {
                    StoreError::Internal(format!("missing ledger {flight_id}/{cabin}"))
                })?;
            ledger
                .release_hold(&hold_legs)
                .map_err(StoreError::from_inventory)?;
        }
        self.write_back(&mut tx, &world, &snapshot).await?;

        sqlx::query(
            "UPDATE seat_holds SET status = 'released', last_updated = now() WHERE id = $1",
        )
        .bind(hold_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        // §8.4 `inventory.seat.released` {flight_id, cabin, seats, timestamp}
        // — one per released leg, atomic with the hold release write.
        for leg in &legs {
            let payload = serde_json::json!({
                "flight_id": leg.flight_id.to_string(),
                "cabin": leg.cabin,
                "seats": u32_of(leg.seats)?,
                "timestamp": outbox_value(&now, "timestamp")?,
            });
            emit_outbox_tx(
                &mut tx,
                "inventory",
                leg.flight_id,
                "inventory.seat.released",
                "seat.released",
                &payload,
            )
            .await?;
        }

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        self.clear_redis_best_effort(&expired, &[hold_id]).await;

        Ok(HoldRecord {
            id: hold_id,
            legs: legs
                .iter()
                .map(|l| HoldLegRecord {
                    flight_id: l.flight_id,
                    cabin: l.cabin.clone(),
                    record_id: l.record_id,
                    seats: u32_of(l.seats).unwrap_or(0),
                })
                .collect(),
            seats: u32_of(row.seats)?,
            status: HoldStatus::Released,
            expires_at: row.expires_at,
            created_by_order: row.created_by_order,
        })
    }

    // -- N3d: ancillary count-based caps (DD-02 / Q27=A) ---------------------

    async fn list_ancillary_caps(
        &self,
        flight_id: Uuid,
    ) -> Result<Vec<AncillaryCapData>, StoreError> {
        self.ensure_flight_exists(flight_id).await?;
        let rows = self.ancillary_cap_rows(flight_id, None).await?;
        rows.iter().map(Self::ancillary_cap_from_row).collect()
    }

    async fn consume_ancillary(
        &self,
        req: AncillaryConsumeRequest,
    ) -> Result<AncillaryCapData, StoreError> {
        self.ensure_flight_exists(req.flight_id).await?;
        self.ensure_ancillary_product(req.product_id).await?;
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        // Upsert-if-missing (Q27=A): a catalog addition gets a cap record on
        // first sale, opening at the product's capacity_cap.
        let product_cap: i32 = sqlx::query_scalar(
            "SELECT capacity_cap FROM products WHERE id = $1 AND category = 'ancillary' AND lifecycle = 'active'",
        )
        .bind(req.product_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?
        .ok_or_else(|| {
            StoreError::Invalid(format!("unknown ancillary product {}", req.product_id))
        })?;
        sqlx::query(
            "INSERT INTO inventory_records (id, flight_id, cabin, record_type, attribute_combination, product_id, total_capacity, available_seats, hold_seats, blocked_seats, confirmed_seats, version)
             VALUES ($1, $2, $3, 'ancillary_cap', NULL, $4, $5, $5, 0, 0, 0, 1)
             ON CONFLICT (flight_id, cabin, product_id) WHERE record_type = 'ancillary_cap' DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(req.flight_id)
        .bind(&req.cabin)
        .bind(req.product_id)
        .bind(product_cap.max(0))
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        // Lock + read the cap row.
        let row = self
            .lock_ancillary_cap_tx(&mut tx, &req.flight_id, &req.cabin, req.product_id)
            .await?
            .ok_or_else(|| {
                StoreError::Internal("ancillary cap vanished after upsert".to_string())
            })?;
        let total = u32_of(row.total_capacity)?;
        let blocked = u32_of(row.blocked_seats)?;
        let held = u32_of(row.hold_seats)?;
        let sold = u32_of(row.confirmed_seats)?;
        let available = total.saturating_sub(blocked + held + sold);
        if req.units > available {
            return Err(StoreError::InsufficientAvailability {
                cabin: req.cabin.clone(),
                requested: req.units,
                available,
            });
        }
        sqlx::query(
            "UPDATE inventory_records
             SET confirmed_seats = confirmed_seats + $4,
                 available_seats = available_seats - $4,
                 version = version + 1,
                 last_updated = now()
             WHERE flight_id = $1 AND cabin = $2 AND product_id = $3 AND record_type = 'ancillary_cap'",
        )
        .bind(req.flight_id)
        .bind(&req.cabin)
        .bind(req.product_id)
        .bind(req.units as i32)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let updated = self
            .ancillary_cap_rows(req.flight_id, Some(req.product_id))
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| StoreError::Internal("ancillary cap missing after consume".into()))?;
        Self::ancillary_cap_from_row(&updated)
    }

    // -- N3d: ancillary count-based caps (DD-02 / Q27=A) ---------------------

    async fn restore_ancillary(
        &self,
        req: AncillaryConsumeRequest,
    ) -> Result<AncillaryCapData, StoreError> {
        self.ensure_flight_exists(req.flight_id).await?;
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        let existing = self
            .lock_ancillary_cap_tx(&mut tx, &req.flight_id, &req.cabin, req.product_id)
            .await?;
        if existing.is_none() {
            return Err(StoreError::Invalid(format!(
                "no ancillary cap record for flight {} cabin {} product {}",
                req.flight_id, req.cabin, req.product_id
            )));
        }
        // Saturating restore: sold never goes below zero.
        sqlx::query(
            "UPDATE inventory_records
             SET confirmed_seats = GREATEST(confirmed_seats - $4, 0),
                 available_seats = total_capacity - blocked_seats - hold_seats - GREATEST(confirmed_seats - $4, 0),
                 version = version + 1,
                 last_updated = now()
             WHERE flight_id = $1 AND cabin = $2 AND product_id = $3 AND record_type = 'ancillary_cap'",
        )
        .bind(req.flight_id)
        .bind(&req.cabin)
        .bind(req.product_id)
        .bind(req.units as i32)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let updated = self
            .ancillary_cap_rows(req.flight_id, Some(req.product_id))
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| StoreError::Internal("ancillary cap missing after restore".into()))?;
        Self::ancillary_cap_from_row(&updated)
    }

    async fn guardrails_get(&self) -> Result<Vec<GuardrailRecord>, StoreError> {
        #[derive(FromRow)]
        struct GuardrailRow {
            id: Uuid,
            scope_type: String,
            scope_ref: Option<Uuid>,
            capacity_cap_pct: i32,
            rate_limit_minutes: i32,
            lock_state: String,
            locked_by: Option<Uuid>,
            circuit_breaker_threshold: Option<serde_json::Value>,
        }
        let rows: Vec<GuardrailRow> = sqlx::query_as(
            "SELECT id, scope_type, scope_ref, capacity_cap_pct, rate_limit_minutes, lock_state, locked_by, circuit_breaker_threshold
             FROM guardrail_configs ORDER BY scope_type, id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        rows.into_iter()
            .map(|row| {
                Ok(GuardrailRecord {
                    id: Some(row.id),
                    scope_type: row.scope_type,
                    scope_ref: row.scope_ref,
                    capacity_cap_pct: u32_of(row.capacity_cap_pct)?,
                    rate_limit_minutes: u32_of(row.rate_limit_minutes)?,
                    lock_state: row.lock_state,
                    locked_by: row.locked_by,
                    circuit_breaker_threshold: row
                        .circuit_breaker_threshold
                        .unwrap_or(serde_json::Value::Null),
                })
            })
            .collect()
    }

    async fn guardrails_put(
        &self,
        configs: Vec<GuardrailRecord>,
    ) -> Result<Vec<GuardrailRecord>, StoreError> {
        for config in configs {
            let id = config.id.unwrap_or_else(Uuid::new_v4);
            sqlx::query(
                "INSERT INTO guardrail_configs (id, scope_type, scope_ref, capacity_cap_pct, rate_limit_minutes, lock_state, locked_by, circuit_breaker_threshold)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                 ON CONFLICT (id) DO UPDATE SET
                   scope_type = EXCLUDED.scope_type,
                   scope_ref = EXCLUDED.scope_ref,
                   capacity_cap_pct = EXCLUDED.capacity_cap_pct,
                   rate_limit_minutes = EXCLUDED.rate_limit_minutes,
                   lock_state = EXCLUDED.lock_state,
                   locked_by = EXCLUDED.locked_by,
                   circuit_breaker_threshold = EXCLUDED.circuit_breaker_threshold,
                   version = guardrail_configs.version + 1",
            )
            .bind(id)
            .bind(&config.scope_type)
            .bind(config.scope_ref)
            .bind(config.capacity_cap_pct as i32)
            .bind(config.rate_limit_minutes as i32)
            .bind(&config.lock_state)
            .bind(config.locked_by)
            .bind(Json(config.circuit_breaker_threshold))
            .execute(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        }
        self.guardrails_get().await
    }

    // -- AI Recommendations implementation ------------------------------------

    async fn submit_recommendation(
        &self,
        req: RecommendationRequest,
    ) -> Result<AIRecommendation, StoreError> {
        if req.delta == 0 {
            return Err(StoreError::Invalid("delta must be non-zero".to_string()));
        }

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        self.expire_due_tx(&mut tx, Utc::now()).await?;

        // Validate flight exists
        let flight_row: Option<FlightRow> = sqlx::query_as(&format!(
            "SELECT {FLIGHT_COLUMNS} FROM flights WHERE id = $1 FOR UPDATE"
        ))
        .bind(req.flight_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        if flight_row.is_none() {
            return Err(StoreError::FlightNotFound(req.flight_id));
        }

        // Validate cabin exists for this flight
        let cabin_row: Option<FlightRow> = sqlx::query_as(&format!(
            "SELECT {FLIGHT_COLUMNS} FROM flights WHERE id = $1 AND total_seats ? $2 FOR UPDATE"
        ))
        .bind(req.flight_id)
        .bind(&req.cabin)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        if cabin_row.is_none() {
            return Err(StoreError::CabinNotFound {
                cabin: req.cabin.clone(),
                flight_id: req.flight_id,
            });
        }

        // Validate record_id exists and is a bucket (not pool)
        let record_row: Option<RecordRow> = sqlx::query_as(
            "SELECT id, flight_id, cabin, record_type, attribute_combination, total_capacity, blocked_seats, hold_seats, confirmed_seats, version
             FROM inventory_records WHERE flight_id = $1 AND cabin = $2 AND id = $3 AND record_type = 'bucket' FOR UPDATE"
        )
        .bind(req.flight_id)
        .bind(&req.cabin)
        .bind(req.record_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        let record_row = record_row.ok_or_else(|| {
            StoreError::Invalid(format!(
                "unknown bucket record {} for flight {} cabin {}",
                req.record_id, req.flight_id, req.cabin
            ))
        })?;

        // Get guardrails
        let guardrails = self.guardrails_get().await?;
        let now = Utc::now();

        // Find recent auto_applied for rate limit
        let recent_auto_applied: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT applied_at FROM ai_recommendations
             WHERE status = 'auto_applied'
               AND (scope->>'flight_id')::uuid = $1
             ORDER BY applied_at DESC LIMIT 1",
        )
        .bind(req.flight_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        // Resolve config for circuit breaker scope
        let resolved = crate::recommendations::resolve_guardrail_config(
            &guardrails,
            req.flight_id,
            &req.cabin,
            req.record_id,
        );

        // Count trailing hour auto_applied for circuit breaker
        let trailing_hour_cutoff = now - Duration::hours(1);
        let trailing_hour_auto_applied_count: i64 = match resolved.scope_type.as_str() {
            "network" => sqlx::query_scalar(
                "SELECT COUNT(*) FROM ai_recommendations
                 WHERE status = 'auto_applied'
                   AND applied_at > $1",
            )
            .bind(trailing_hour_cutoff)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?,
            "flight" => {
                let flight_id = resolved.scope_ref.unwrap();
                sqlx::query_scalar(
                    "SELECT COUNT(*) FROM ai_recommendations
                     WHERE status = 'auto_applied'
                       AND applied_at > $1
                       AND (scope->>'flight_id')::uuid = $2",
                )
                .bind(trailing_hour_cutoff)
                .bind(flight_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| StoreError::Internal(e.to_string()))?
            }
            "cabin" => {
                let cabin = &req.cabin;
                sqlx::query_scalar(
                    "SELECT COUNT(*) FROM ai_recommendations
                     WHERE status = 'auto_applied'
                       AND applied_at > $1
                       AND scope->>'cabin' = $2",
                )
                .bind(trailing_hour_cutoff)
                .bind(cabin)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| StoreError::Internal(e.to_string()))?
            }
            "bucket" => {
                let record_id = resolved.scope_ref.unwrap();
                sqlx::query_scalar(
                    "SELECT COUNT(*) FROM ai_recommendations
                     WHERE status = 'auto_applied'
                       AND applied_at > $1
                       AND (scope->>'record_id')::uuid = $2",
                )
                .bind(trailing_hour_cutoff)
                .bind(record_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| StoreError::Internal(e.to_string()))?
            }
            _ => 0,
        };

        // Load world for evaluation
        let (world, _snapshot) = self.load_world(&mut tx, &[req.flight_id]).await?;

        let eval = crate::recommendations::evaluate_all_controls(
            &guardrails,
            req.flight_id,
            &req.cabin,
            req.record_id,
            req.delta,
            recent_auto_applied,
            trailing_hour_auto_applied_count as u32,
            now,
            &world,
        )?;

        let scope = crate::recommendations::build_scope(req.flight_id, &req.cabin, req.record_id);
        let proposed_change =
            crate::recommendations::build_proposed_change(req.record_id, req.delta);
        let before_state = crate::recommendations::build_before_state(
            &eval.bucket_snapshot,
            req.flight_id,
            &req.cabin,
        );

        let status = if eval.floor_failed {
            RecommendationStatus::Rejected
        } else if eval.any_other_failed {
            RecommendationStatus::Pending
        } else {
            RecommendationStatus::AutoApplied
        };

        let mut after_state = serde_json::json!({});
        let mut applied_at = None;

        if status == RecommendationStatus::AutoApplied {
            // Apply capacity change in same transaction
            let new_pool_capacity =
                (eval.bucket_snapshot.pool_capacity as i64 - req.delta as i64) as i32;
            let result = sqlx::query(
                "UPDATE inventory_records
                 SET total_capacity = $2,
                     available_seats = $2 - (blocked_seats + hold_seats + confirmed_seats),
                     version = version + 1,
                     last_updated = now()
                 WHERE flight_id = $1 AND cabin = $3 AND record_type = 'pool'",
            )
            .bind(req.flight_id)
            .bind(new_pool_capacity)
            .bind(&req.cabin)
            .execute(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
            if result.rows_affected() != 1 {
                return Err(StoreError::Internal(format!(
                    "expected exactly one pool record for flight {} cabin {}",
                    req.flight_id, req.cabin
                )));
            }

            let new_bucket_capacity =
                (eval.bucket_snapshot.bucket_capacity as i64 + req.delta as i64) as i32;
            let result = sqlx::query(
                "UPDATE inventory_records
                 SET total_capacity = $2,
                     available_seats = $2 - (blocked_seats + hold_seats + confirmed_seats),
                     version = version + 1,
                     last_updated = now()
                 WHERE id = $1",
            )
            .bind(req.record_id)
            .bind(new_bucket_capacity)
            .execute(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
            if result.rows_affected() != 1 {
                return Err(StoreError::Internal(format!(
                    "expected exactly one bucket record {}",
                    req.record_id
                )));
            }

            // Get updated committed for after_state
            let bucket_row: RecordRow = sqlx::query_as(
                "SELECT id, flight_id, cabin, record_type, attribute_combination, total_capacity, blocked_seats, hold_seats, confirmed_seats, version
                 FROM inventory_records WHERE id = $1"
            )
            .bind(req.record_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

            let pool_row: RecordRow = sqlx::query_as(
                "SELECT id, flight_id, cabin, record_type, attribute_combination, total_capacity, blocked_seats, hold_seats, confirmed_seats, version
                 FROM inventory_records WHERE flight_id = $1 AND cabin = $2 AND record_type = 'pool'"
            )
            .bind(req.flight_id)
            .bind(&req.cabin)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

            let bucket_committed =
                bucket_row.blocked_seats + bucket_row.hold_seats + bucket_row.confirmed_seats;
            let pool_committed =
                pool_row.blocked_seats + pool_row.hold_seats + pool_row.confirmed_seats;

            after_state = crate::recommendations::build_after_state(
                new_bucket_capacity as u32,
                new_pool_capacity as u32,
                bucket_committed as u32,
                pool_committed as u32,
                &eval.bucket_snapshot,
                req.flight_id,
                &req.cabin,
            );
            applied_at = Some(now);
        }

        let recommendation = AIRecommendation {
            id: Uuid::new_v4(),
            scope,
            proposed_change,
            before_state,
            after_state,
            status,
            guardrail_checks: eval.checks,
            model_version: req.model_version,
            created_at: now,
            updated_at: now,
            applied_at,
            applied_by: None,
        };

        // Insert recommendation
        sqlx::query(
            "INSERT INTO ai_recommendations (id, scope, proposed_change, before_state, after_state, status, guardrail_checks, model_version, created_at, updated_at, applied_at, applied_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)"
        )
        .bind(recommendation.id)
        .bind(Json(recommendation.scope.clone()))
        .bind(Json(recommendation.proposed_change.clone()))
        .bind(Json(recommendation.before_state.clone()))
        .bind(Json(recommendation.after_state.clone()))
        .bind(recommendation.status.as_str())
        .bind(Json(serde_json::to_value(&recommendation.guardrail_checks).unwrap()))
        .bind(&recommendation.model_version)
        .bind(recommendation.created_at)
        .bind(recommendation.updated_at)
        .bind(recommendation.applied_at)
        .bind(recommendation.applied_by)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        Ok(recommendation)
    }

    async fn list_recommendations(
        &self,
        query: &RecommendationListQuery,
    ) -> Result<AIRecommendationPage, StoreError> {
        let limit = query.limit.unwrap_or(50).clamp(1, 200);
        let offset: i64 = match query.cursor.as_deref() {
            Some(cursor) => cursor.parse().map_err(|_| {
                StoreError::Invalid(format!("cursor '{cursor}' is not a valid offset"))
            })?,
            None => 0,
        };
        if offset < 0 {
            return Err(StoreError::Invalid(
                "cursor must be a non-negative offset".to_string(),
            ));
        }

        let status_filter = query.status.map(|s| s.as_str().to_string());

        #[derive(FromRow)]
        struct RecRow {
            id: Uuid,
            scope: Json<serde_json::Value>,
            proposed_change: Json<serde_json::Value>,
            before_state: Json<serde_json::Value>,
            after_state: Json<serde_json::Value>,
            status: String,
            guardrail_checks: Json<serde_json::Value>,
            model_version: Option<String>,
            created_at: DateTime<Utc>,
            updated_at: DateTime<Utc>,
            applied_at: Option<DateTime<Utc>>,
            applied_by: Option<Uuid>,
        }

        let rows: Vec<RecRow> = sqlx::query_as(
            "SELECT id, scope, proposed_change, before_state, after_state, status, guardrail_checks, model_version, created_at, updated_at, applied_at, applied_by
             FROM ai_recommendations
             WHERE ($1::text IS NULL OR status = $1)
             ORDER BY created_at DESC, id DESC
             OFFSET $2 LIMIT $3"
        )
        .bind(status_filter)
        .bind(offset)
        .bind(limit + 1)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let mut items: Vec<AIRecommendation> = rows
            .into_iter()
            .filter_map(|row| {
                let status = match row.status.as_str() {
                    "pending" => RecommendationStatus::Pending,
                    "auto_applied" => RecommendationStatus::AutoApplied,
                    "approved" => RecommendationStatus::Approved,
                    "rejected" => RecommendationStatus::Rejected,
                    "rolled_back" => RecommendationStatus::RolledBack,
                    _ => return None,
                };
                let checks: Vec<GuardrailCheck> =
                    serde_json::from_value(row.guardrail_checks.0).unwrap_or_default();
                Some(AIRecommendation {
                    id: row.id,
                    scope: row.scope.0,
                    proposed_change: row.proposed_change.0,
                    before_state: row.before_state.0,
                    after_state: row.after_state.0,
                    status,
                    guardrail_checks: checks,
                    model_version: row.model_version,
                    created_at: row.created_at,
                    updated_at: row.updated_at,
                    applied_at: row.applied_at,
                    applied_by: row.applied_by,
                })
            })
            .collect();

        let has_more = items.len() > limit as usize;
        let next_cursor = if has_more {
            Some((offset + limit).to_string())
        } else {
            None
        };
        items.truncate(limit as usize);

        Ok(AIRecommendationPage { items, next_cursor })
    }

    async fn approve_recommendation(&self, id: Uuid) -> Result<AIRecommendation, StoreError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        // Lock the recommendation row
        #[derive(FromRow)]
        struct RecRow {
            id: Uuid,
            scope: Json<serde_json::Value>,
            proposed_change: Json<serde_json::Value>,
            before_state: Json<serde_json::Value>,
            after_state: Json<serde_json::Value>,
            status: String,
            guardrail_checks: Json<serde_json::Value>,
            model_version: Option<String>,
            created_at: DateTime<Utc>,
            updated_at: DateTime<Utc>,
            applied_at: Option<DateTime<Utc>>,
            applied_by: Option<Uuid>,
        }
        let rec_row: Option<RecRow> = sqlx::query_as(
            "SELECT id, scope, proposed_change, before_state, after_state, status, guardrail_checks, model_version, created_at, updated_at, applied_at, applied_by
             FROM ai_recommendations WHERE id = $1 FOR UPDATE"
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let mut rec_row = rec_row.ok_or(StoreError::RecommendationNotFound(id))?;

        let status = match rec_row.status.as_str() {
            "pending" => RecommendationStatus::Pending,
            "auto_applied" => RecommendationStatus::AutoApplied,
            "approved" => RecommendationStatus::Approved,
            "rejected" => RecommendationStatus::Rejected,
            "rolled_back" => RecommendationStatus::RolledBack,
            _ => {
                return Err(StoreError::Internal(
                    "invalid recommendation status".to_string(),
                ))
            }
        };

        if status != RecommendationStatus::Pending {
            return Err(StoreError::Conflict(
                "only pending recommendations can be approved".to_string(),
            ));
        }

        // Extract details
        let flight_id = rec_row
            .scope
            .0
            .get("flight_id")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| StoreError::Invalid("invalid scope flight_id".to_string()))?;
        let cabin = rec_row
            .scope
            .0
            .get("cabin")
            .and_then(|v| v.as_str())
            .ok_or_else(|| StoreError::Invalid("invalid scope cabin".to_string()))?
            .to_string();
        let record_id = rec_row
            .scope
            .0
            .get("record_id")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| StoreError::Invalid("invalid scope record_id".to_string()))?;
        let delta = rec_row
            .proposed_change
            .0
            .get("delta")
            .and_then(|v| v.as_i64())
            .ok_or_else(|| StoreError::Invalid("invalid proposed_change delta".to_string()))?
            as i32;

        // Load world and check floor
        self.expire_due_tx(&mut tx, Utc::now()).await?;
        let (world, _snapshot) = self.load_world(&mut tx, &[flight_id]).await?;
        let bucket_snapshot =
            crate::recommendations::find_bucket_and_pool(&world, flight_id, &cabin, record_id)?;

        // Compute candidate capacities in i64, check for overflow/negative before casting
        let new_bucket_i64 = bucket_snapshot.bucket_capacity as i64 + delta as i64;
        let new_pool_i64 = bucket_snapshot.pool_capacity as i64 - delta as i64;
        let new_bucket_capacity = u32::try_from(new_bucket_i64)
            .map_err(|_| StoreError::Invalid("new bucket capacity out of range".to_string()))?;
        let new_pool_capacity = u32::try_from(new_pool_i64)
            .map_err(|_| StoreError::Invalid("new pool capacity out of range".to_string()))?;

        // Build pre-apply snapshot (rebased on current capacities) for before_state
        let pre_apply_bucket_capacity = bucket_snapshot.bucket_capacity;
        let pre_apply_pool_capacity = bucket_snapshot.pool_capacity;
        let pre_apply_before_state = crate::recommendations::build_before_state(
            &crate::recommendations::BucketSnapshot {
                bucket_record_id: bucket_snapshot.bucket_record_id,
                bucket_capacity: pre_apply_bucket_capacity,
                bucket_committed: bucket_snapshot.bucket_committed,
                pool_record_id: bucket_snapshot.pool_record_id,
                pool_capacity: pre_apply_pool_capacity,
                pool_committed: bucket_snapshot.pool_committed,
                cabin_total: bucket_snapshot.cabin_total,
            },
            flight_id,
            &cabin,
        );

        // Floor re-check using checked i64 values
        let floor_ok = crate::recommendations::check_floor_at_apply(
            &world,
            flight_id,
            &cabin,
            record_id,
            new_bucket_capacity,
            new_pool_capacity,
        )?;

        if !floor_ok {
            return Err(StoreError::Conflict(
                "floor invariant violated at apply time".to_string(),
            ));
        }

        // Apply capacity change
        let result = sqlx::query(
            "UPDATE inventory_records
             SET total_capacity = $2,
                 available_seats = $2 - (blocked_seats + hold_seats + confirmed_seats),
                 version = version + 1,
                 last_updated = now()
             WHERE flight_id = $1 AND cabin = $3 AND record_type = 'pool'",
        )
        .bind(flight_id)
        .bind(new_pool_capacity as i32)
        .bind(&cabin)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        if result.rows_affected() != 1 {
            return Err(StoreError::Internal(format!(
                "expected exactly one pool record for flight {} cabin {}",
                flight_id, cabin
            )));
        }

        let result = sqlx::query(
            "UPDATE inventory_records
             SET total_capacity = $2,
                 available_seats = $2 - (blocked_seats + hold_seats + confirmed_seats),
                 version = version + 1,
                 last_updated = now()
             WHERE id = $1",
        )
        .bind(record_id)
        .bind(new_bucket_capacity as i32)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        if result.rows_affected() != 1 {
            return Err(StoreError::Internal(format!(
                "expected exactly one bucket record {}",
                record_id
            )));
        }

        // Get updated committed for after_state
        let bucket_row: RecordRow = sqlx::query_as(
            "SELECT id, flight_id, cabin, record_type, attribute_combination, total_capacity, blocked_seats, hold_seats, confirmed_seats, version
             FROM inventory_records WHERE id = $1"
        )
        .bind(record_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let pool_row: RecordRow = sqlx::query_as(
            "SELECT id, flight_id, cabin, record_type, attribute_combination, total_capacity, blocked_seats, hold_seats, confirmed_seats, version
             FROM inventory_records WHERE flight_id = $1 AND cabin = $2 AND record_type = 'pool'"
        )
        .bind(flight_id)
        .bind(&cabin)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let bucket_committed =
            bucket_row.blocked_seats + bucket_row.hold_seats + bucket_row.confirmed_seats;
        let pool_committed =
            pool_row.blocked_seats + pool_row.hold_seats + pool_row.confirmed_seats;

        let now = Utc::now();
        let after_state = crate::recommendations::build_after_state(
            new_bucket_capacity,
            new_pool_capacity,
            bucket_committed as u32,
            pool_committed as u32,
            &bucket_snapshot,
            flight_id,
            &cabin,
        );

        // Update recommendation with refreshed before_state and new after_state
        sqlx::query(
            "UPDATE ai_recommendations
             SET status = 'approved', before_state = $2, after_state = $3, updated_at = $4, applied_at = $4
             WHERE id = $1",
        )
        .bind(id)
        .bind(Json(pre_apply_before_state.clone()))
        .bind(Json(after_state.clone()))
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let checks: Vec<GuardrailCheck> =
            serde_json::from_value(rec_row.guardrail_checks.0).unwrap_or_default();

        Ok(AIRecommendation {
            id: rec_row.id,
            scope: rec_row.scope.0,
            proposed_change: rec_row.proposed_change.0,
            before_state: pre_apply_before_state,
            after_state,
            status: RecommendationStatus::Approved,
            guardrail_checks: checks,
            model_version: rec_row.model_version,
            created_at: rec_row.created_at,
            updated_at: now,
            applied_at: Some(now),
            applied_by: None,
        })
    }

    async fn reject_recommendation(&self, id: Uuid) -> Result<AIRecommendation, StoreError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        #[derive(FromRow)]
        struct RecRow {
            id: Uuid,
            scope: Json<serde_json::Value>,
            proposed_change: Json<serde_json::Value>,
            before_state: Json<serde_json::Value>,
            after_state: Json<serde_json::Value>,
            status: String,
            guardrail_checks: Json<serde_json::Value>,
            model_version: Option<String>,
            created_at: DateTime<Utc>,
            updated_at: DateTime<Utc>,
            applied_at: Option<DateTime<Utc>>,
            applied_by: Option<Uuid>,
        }
        let rec_row: Option<RecRow> = sqlx::query_as(
            "SELECT id, scope, proposed_change, before_state, after_state, status, guardrail_checks, model_version, created_at, updated_at, applied_at, applied_by
             FROM ai_recommendations WHERE id = $1 FOR UPDATE"
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let mut rec_row = rec_row.ok_or(StoreError::RecommendationNotFound(id))?;

        let status = match rec_row.status.as_str() {
            "pending" => RecommendationStatus::Pending,
            "auto_applied" => RecommendationStatus::AutoApplied,
            "approved" => RecommendationStatus::Approved,
            "rejected" => RecommendationStatus::Rejected,
            "rolled_back" => RecommendationStatus::RolledBack,
            _ => {
                return Err(StoreError::Internal(
                    "invalid recommendation status".to_string(),
                ))
            }
        };

        if status != RecommendationStatus::Pending {
            return Err(StoreError::Conflict(
                "only pending recommendations can be rejected".to_string(),
            ));
        }

        let now = Utc::now();
        sqlx::query(
            "UPDATE ai_recommendations SET status = 'rejected', updated_at = $2 WHERE id = $1",
        )
        .bind(id)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let checks: Vec<GuardrailCheck> =
            serde_json::from_value(rec_row.guardrail_checks.0).unwrap_or_default();

        Ok(AIRecommendation {
            id: rec_row.id,
            scope: rec_row.scope.0,
            proposed_change: rec_row.proposed_change.0,
            before_state: rec_row.before_state.0,
            after_state: rec_row.after_state.0,
            status: RecommendationStatus::Rejected,
            guardrail_checks: checks,
            model_version: rec_row.model_version,
            created_at: rec_row.created_at,
            updated_at: now,
            applied_at: rec_row.applied_at,
            applied_by: rec_row.applied_by,
        })
    }

    async fn rollback_recommendation(&self, id: Uuid) -> Result<AIRecommendation, StoreError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        #[derive(FromRow)]
        struct RecRow {
            id: Uuid,
            scope: Json<serde_json::Value>,
            proposed_change: Json<serde_json::Value>,
            before_state: Json<serde_json::Value>,
            after_state: Json<serde_json::Value>,
            status: String,
            guardrail_checks: Json<serde_json::Value>,
            model_version: Option<String>,
            created_at: DateTime<Utc>,
            updated_at: DateTime<Utc>,
            applied_at: Option<DateTime<Utc>>,
            applied_by: Option<Uuid>,
        }
        let rec_row: Option<RecRow> = sqlx::query_as(
            "SELECT id, scope, proposed_change, before_state, after_state, status, guardrail_checks, model_version, created_at, updated_at, applied_at, applied_by
             FROM ai_recommendations WHERE id = $1 FOR UPDATE"
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let mut rec_row = rec_row.ok_or(StoreError::RecommendationNotFound(id))?;

        let status = match rec_row.status.as_str() {
            "pending" => RecommendationStatus::Pending,
            "auto_applied" => RecommendationStatus::AutoApplied,
            "approved" => RecommendationStatus::Approved,
            "rejected" => RecommendationStatus::Rejected,
            "rolled_back" => RecommendationStatus::RolledBack,
            _ => {
                return Err(StoreError::Internal(
                    "invalid recommendation status".to_string(),
                ))
            }
        };

        if !matches!(
            status,
            RecommendationStatus::AutoApplied | RecommendationStatus::Approved
        ) {
            return Err(StoreError::Conflict(
                "only auto_applied or approved recommendations can be rolled back".to_string(),
            ));
        }

        // Extract before_state
        let flight_id = rec_row
            .before_state
            .0
            .get("flight_id")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| StoreError::Invalid("invalid before_state flight_id".to_string()))?;
        let cabin = rec_row
            .before_state
            .0
            .get("cabin")
            .and_then(|v| v.as_str())
            .ok_or_else(|| StoreError::Invalid("invalid before_state cabin".to_string()))?
            .to_string();
        let record_id = rec_row
            .before_state
            .0
            .get("record_id")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| StoreError::Invalid("invalid before_state record_id".to_string()))?;
        let before_bucket_capacity = rec_row
            .before_state
            .0
            .get("bucket_capacity")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| {
                StoreError::Invalid("invalid before_state bucket_capacity".to_string())
            })? as u32;
        let before_pool_capacity = rec_row
            .before_state
            .0
            .get("pool_capacity")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| StoreError::Invalid("invalid before_state pool_capacity".to_string()))?
            as u32;

        // Check floor
        self.expire_due_tx(&mut tx, Utc::now()).await?;
        let (world, _snapshot) = self.load_world(&mut tx, &[flight_id]).await?;

        let floor_ok = crate::recommendations::check_floor_at_apply(
            &world,
            flight_id,
            &cabin,
            record_id,
            before_bucket_capacity,
            before_pool_capacity,
        )?;

        if !floor_ok {
            return Err(StoreError::Conflict(
                "floor invariant would be violated on rollback".to_string(),
            ));
        }

        // Rollback capacity change
        let result = sqlx::query(
            "UPDATE inventory_records
             SET total_capacity = $2,
                 available_seats = $2 - (blocked_seats + hold_seats + confirmed_seats),
                 version = version + 1,
                 last_updated = now()
             WHERE flight_id = $1 AND cabin = $3 AND record_type = 'pool'",
        )
        .bind(flight_id)
        .bind(before_pool_capacity as i32)
        .bind(&cabin)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        if result.rows_affected() != 1 {
            return Err(StoreError::Internal(format!(
                "expected exactly one pool record for flight {} cabin {}",
                flight_id, cabin
            )));
        }

        let result = sqlx::query(
            "UPDATE inventory_records
             SET total_capacity = $2,
                 available_seats = $2 - (blocked_seats + hold_seats + confirmed_seats),
                 version = version + 1,
                 last_updated = now()
             WHERE id = $1",
        )
        .bind(record_id)
        .bind(before_bucket_capacity as i32)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        if result.rows_affected() != 1 {
            return Err(StoreError::Internal(format!(
                "expected exactly one bucket record {}",
                record_id
            )));
        }

        let now = Utc::now();
        sqlx::query(
            "UPDATE ai_recommendations
             SET status = 'rolled_back', after_state = $2, updated_at = $3
             WHERE id = $1",
        )
        .bind(id)
        .bind(Json(rec_row.before_state.0.clone()))
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let before_state = rec_row.before_state.0.clone();
        let checks: Vec<GuardrailCheck> =
            serde_json::from_value(rec_row.guardrail_checks.0).unwrap_or_default();

        Ok(AIRecommendation {
            id: rec_row.id,
            scope: rec_row.scope.0,
            proposed_change: rec_row.proposed_change.0,
            before_state: before_state.clone(),
            after_state: before_state,
            status: RecommendationStatus::RolledBack,
            guardrail_checks: checks,
            model_version: rec_row.model_version,
            created_at: rec_row.created_at,
            updated_at: now,
            applied_at: rec_row.applied_at,
            applied_by: rec_row.applied_by,
        })
    }

    async fn list_flights(&self, query: &FlightListQuery) -> Result<FlightPage, StoreError> {
        let limit = query.limit.unwrap_or(50).clamp(1, 500);
        let offset: i64 = match query.cursor.as_deref() {
            Some(cursor) => cursor.parse().map_err(|_| {
                StoreError::Invalid(format!("cursor '{cursor}' is not a valid offset"))
            })?,
            None => 0,
        };
        if offset < 0 {
            return Err(StoreError::Invalid(
                "cursor must be a non-negative offset".to_string(),
            ));
        }
        // Fetch limit+1 to decide `next_cursor` without a COUNT query.
        let rows: Vec<FlightRow> = sqlx::query_as(&format!(
            "SELECT {FLIGHT_COLUMNS} FROM flights
             WHERE ($1::date IS NULL OR departure_date >= $1)
               AND ($2::date IS NULL OR departure_date <= $2)
               AND ($3::text IS NULL OR status = $3)
               AND ($4::text IS NULL OR departure_airport = $4)
               AND ($5::text IS NULL OR arrival_airport = $5)
             ORDER BY departure_date, departure_time, flight_number, id
             OFFSET $6 LIMIT $7"
        ))
        .bind(query.date_from)
        .bind(query.date_to)
        .bind(query.status.clone())
        .bind(query.origin.clone())
        .bind(query.destination.clone())
        .bind(offset)
        .bind(limit + 1)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let has_more = rows.len() as i64 > limit;
        let mut items = Vec::with_capacity(rows.len().min(limit as usize));
        for row in rows.into_iter().take(limit as usize) {
            items.push(row_to_flight(&row)?);
        }
        Ok(FlightPage {
            items,
            next_cursor: if has_more {
                Some((offset + limit).to_string())
            } else {
                None
            },
        })
    }

    async fn get_flight(&self, flight_id: Uuid) -> Result<Option<FlightData>, StoreError> {
        let row: Option<FlightRow> = sqlx::query_as(&format!(
            "SELECT {FLIGHT_COLUMNS} FROM flights WHERE id = $1"
        ))
        .bind(flight_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        row.as_ref().map(row_to_flight).transpose()
    }

    async fn create_flight(&self, req: FlightCreateData) -> Result<FlightData, StoreError> {
        validate_flight_create(&req)?;
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        let flight_id = Uuid::new_v4();
        let total_seats = Json(
            serde_json::to_value(&req.total_seats)
                .map_err(|e| StoreError::Internal(e.to_string()))?,
        );
        let row: FlightRow = sqlx::query_as(&format!(
            "INSERT INTO flights (id, flight_number, departure_date, departure_airport, arrival_airport, departure_time, arrival_time, aircraft_type, total_seats, status)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'scheduled')
             RETURNING {FLIGHT_COLUMNS}"
        ))
        .bind(flight_id)
        .bind(&req.flight_number)
        .bind(req.departure_date)
        .bind(&req.departure_airport)
        .bind(&req.arrival_airport)
        .bind(req.departure_time)
        .bind(req.arrival_time)
        .bind(&req.aircraft_type)
        .bind(total_seats)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(format!("flight insert failed: {e}")))?;

        // Open Model C inventory (buckets + pool per cabin) in the same
        // transaction — a flight never exists without its inventory layout.
        for (cabin, cabin_total) in &req.total_seats {
            self.open_cabin_records_tx(&mut tx, flight_id, cabin, *cabin_total)
                .await?;
        }
        // N3d / Q27=A: eager-opening of the per-cabin ancillary count caps in
        // the same transaction (mirrors MemoryStore::create_flight), so a
        // fresh flight is immediately sellable for ancillaries too.
        let cabins: Vec<String> = req.total_seats.keys().cloned().collect();
        self.open_ancillary_caps_tx(&mut tx, flight_id, &cabins)
            .await?;
        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        self.regenerate_forecasts().await?;
        row_to_flight(&row)
    }

    async fn update_flight(
        &self,
        flight_id: Uuid,
        req: FlightCreateData,
    ) -> Result<FlightData, StoreError> {
        validate_flight_create(&req)?;
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        let existing = self.lock_flight_row(&mut tx, flight_id).await?;
        let old = row_to_flight(&existing)?;
        let capacity_changed = old.total_seats != req.total_seats;

        if capacity_changed {
            let current = self.cabin_current_tx(&mut tx, flight_id).await?;
            let (violations, adjustments) = plan_capacity_change(&current, &req.total_seats);
            if !violations.is_empty() {
                // Contract: PUT with an infeasible capacity change -> 409.
                return Err(StoreError::Conflict(violation_summary(&violations)));
            }
            self.apply_adjustments_tx(&mut tx, flight_id, &adjustments)
                .await?;
        }

        let updated: FlightRow = sqlx::query_as(&format!(
            "UPDATE flights
             SET flight_number = $2, departure_date = $3, departure_airport = $4,
                 arrival_airport = $5, departure_time = $6, arrival_time = $7,
                 aircraft_type = $8, total_seats = $9, updated_at = now()
             WHERE id = $1
             RETURNING {FLIGHT_COLUMNS}"
        ))
        .bind(flight_id)
        .bind(&req.flight_number)
        .bind(req.departure_date)
        .bind(&req.departure_airport)
        .bind(&req.arrival_airport)
        .bind(req.departure_time)
        .bind(req.arrival_time)
        .bind(&req.aircraft_type)
        .bind(Json(
            serde_json::to_value(&req.total_seats)
                .map_err(|e| StoreError::Internal(e.to_string()))?,
        ))
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(format!("flight update failed: {e}")))?;

        // FR-FLT-05: schedule changes emit `flight.schedule.changed` so the
        // notification service can run involuntary servicing (PRD §3.4.2).
        // The publisher draining the outbox lands with N8 (Q17).
        let mut changes = serde_json::Map::new();
        macro_rules! record_change {
            ($field:literal, $old:expr, $new:expr) => {
                if $old != $new {
                    changes.insert(
                        $field.to_string(),
                        serde_json::json!({
                            "old": outbox_value(&$old, $field)?,
                            "new": outbox_value(&$new, $field)?,
                        }),
                    );
                }
            };
        }
        record_change!("flight_number", old.flight_number, req.flight_number);
        record_change!("departure_date", old.departure_date, req.departure_date);
        record_change!(
            "departure_airport",
            old.departure_airport,
            req.departure_airport
        );
        record_change!("arrival_airport", old.arrival_airport, req.arrival_airport);
        record_change!("departure_time", old.departure_time, req.departure_time);
        record_change!("arrival_time", old.arrival_time, req.arrival_time);
        record_change!("aircraft_type", old.aircraft_type, req.aircraft_type);
        record_change!("total_seats", old.total_seats, req.total_seats);
        if !changes.is_empty() || capacity_changed {
            emit_outbox_tx(
                &mut tx,
                "flight",
                flight_id,
                "flight.schedule.changed",
                "schedule.changed",
                &serde_json::json!({
                    "flight_id": flight_id.to_string(),
                    "changes": changes,
                    "inventory_recalculated": capacity_changed,
                }),
            )
            .await?;
        }

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        self.regenerate_forecasts().await?;
        row_to_flight(&updated)
    }

    async fn equipment_swap(
        &self,
        flight_id: Uuid,
        req: EquipmentSwapData,
    ) -> Result<SwapOutcome, StoreError> {
        if req.aircraft_type.trim().is_empty() {
            return Err(StoreError::Invalid(
                "aircraft_type must not be empty".to_string(),
            ));
        }
        if req.total_seats.is_empty() {
            return Err(StoreError::Invalid(
                "total_seats must list at least one cabin".to_string(),
            ));
        }
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        let existing = self.lock_flight_row(&mut tx, flight_id).await?;
        let old = row_to_flight(&existing)?;

        let current = self.cabin_current_tx(&mut tx, flight_id).await?;
        let (violations, adjustments) = plan_capacity_change(&current, &req.total_seats);
        if !violations.is_empty() {
            // Contract: 422 with the violation list; transaction rolls back,
            // nothing is modified ("operator must adjust buckets/pool first").
            return Ok(SwapOutcome {
                applied: false,
                invariant_violations: violations,
                recalculated_flights: 0,
            });
        }

        self.apply_adjustments_tx(&mut tx, flight_id, &adjustments)
            .await?;
        sqlx::query(
            "UPDATE flights SET aircraft_type = $2, total_seats = $3, updated_at = now() WHERE id = $1",
        )
        .bind(flight_id)
        .bind(&req.aircraft_type)
        .bind(Json(
            serde_json::to_value(&req.total_seats)
                .map_err(|e| StoreError::Internal(e.to_string()))?,
        ))
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(format!("equipment swap update failed: {e}")))?;

        emit_outbox_tx(
            &mut tx,
            "flight",
            flight_id,
            "flight.schedule.changed",
            "schedule.changed",
            &serde_json::json!({
                "flight_id": flight_id.to_string(),
                "equipment_swap": true,
                "aircraft_type": {
                    "old": outbox_value(&old.aircraft_type, "aircraft_type")?,
                    "new": outbox_value(&req.aircraft_type, "aircraft_type")?,
                },
                "total_seats": {
                    "old": outbox_value(&old.total_seats, "total_seats")?,
                    "new": outbox_value(&req.total_seats, "total_seats")?,
                },
                "reason": outbox_value(&req.reason, "reason")?,
                "recalculated_flights": 1,
            }),
        )
        .await?;

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        self.regenerate_forecasts().await?;
        Ok(SwapOutcome {
            applied: true,
            invariant_violations: Vec::new(),
            recalculated_flights: 1,
        })
    }

    async fn list_forecasts(&self, query: &ForecastListQuery) -> Result<ForecastPage, StoreError> {
        let limit = query.limit.unwrap_or(50).clamp(1, 500);
        let offset: i64 = match query.cursor.as_deref() {
            Some(cursor) => cursor.parse().map_err(|_| {
                StoreError::Invalid(format!("cursor '{cursor}' is not a valid offset"))
            })?,
            None => 0,
        };
        if offset < 0 {
            return Err(StoreError::Invalid(
                "cursor must be a non-negative offset".to_string(),
            ));
        }
        let rows: Vec<ForecastRow> = sqlx::query_as(&format!(
            "SELECT {FORECAST_COLUMNS} FROM forecasts
             WHERE ($1::uuid IS NULL OR flight_id = $1)
               AND ($2::date IS NULL OR forecast_date >= $2)
               AND ($3::date IS NULL OR forecast_date <= $3)
             ORDER BY forecast_date, flight_id, cabin
             OFFSET $4 LIMIT $5"
        ))
        .bind(query.flight_id)
        .bind(query.date_from)
        .bind(query.date_to)
        .bind(offset)
        .bind(limit + 1)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        let has_more = rows.len() as i64 > limit;
        let mut items = Vec::with_capacity(rows.len().min(limit as usize));
        for row in rows.into_iter().take(limit as usize) {
            items.push(forecast_from_row(&row)?);
        }
        Ok(ForecastPage {
            items,
            next_cursor: if has_more {
                Some((offset + limit).to_string())
            } else {
                None
            },
        })
    }

    async fn list_od_forecasts(
        &self,
        query: &OdForecastListQuery,
    ) -> Result<OdForecastPage, StoreError> {
        let limit = query.limit.unwrap_or(50).clamp(1, 500);
        let offset: i64 = match query.cursor.as_deref() {
            Some(cursor) => cursor.parse().map_err(|_| {
                StoreError::Invalid(format!("cursor '{cursor}' is not a valid offset"))
            })?,
            None => 0,
        };
        if offset < 0 {
            return Err(StoreError::Invalid(
                "cursor must be a non-negative offset".to_string(),
            ));
        }
        let rows: Vec<OdForecastRow> = sqlx::query_as(
            "SELECT f.id, f.od_pair_id, p.origin, p.destination, f.departure_date,
                    f.cabin, f.predicted_pax, f.confidence_lower, f.confidence_upper,
                    f.model_version, f.created_at, f.updated_at
             FROM od_forecasts f
             JOIN od_pairs p ON p.id = f.od_pair_id
             WHERE ($1::text IS NULL OR p.origin = $1)
               AND ($2::text IS NULL OR p.destination = $2)
               AND ($3::date IS NULL OR f.departure_date >= $3)
               AND ($4::date IS NULL OR f.departure_date <= $4)
             ORDER BY f.departure_date, p.origin, p.destination, f.cabin
             OFFSET $5 LIMIT $6",
        )
        .bind(query.origin.clone())
        .bind(query.destination.clone())
        .bind(query.date_from)
        .bind(query.date_to)
        .bind(offset)
        .bind(limit + 1)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        let has_more = rows.len() as i64 > limit;
        let mut items = Vec::with_capacity(rows.len().min(limit as usize));
        for row in rows.into_iter().take(limit as usize) {
            items.push(od_forecast_from_row(&row)?);
        }
        Ok(OdForecastPage {
            items,
            next_cursor: if has_more {
                Some((offset + limit).to_string())
            } else {
                None
            },
        })
    }

    /// Test utility (not exposed via any route): wipes transactional state
    /// and restores only the legacy demo seed. The deterministic fixture
    /// network (fixtures/seed-network.json) is NOT reloaded here; it is
    /// restored idempotently on the next service connect via
    /// `seed::load_fixture_network`.
    async fn reset(&self) -> Result<(), StoreError> {
        for statement in [
            "DELETE FROM od_forecasts",
            "DELETE FROM forecasts",
            "DELETE FROM seat_hold_legs",
            "DELETE FROM seat_holds",
            "DELETE FROM inventory_records",
            "DELETE FROM flights",
            "DELETE FROM guardrail_configs",
        ] {
            sqlx::query(statement)
                .execute(&self.pool)
                .await
                .map_err(|e| StoreError::Internal(e.to_string()))?;
        }
        self.seed().await?;
        // Leave forecasts matching the (demo-only) reseeded network: stale
        // od_forecasts are gone above, fixtures reload on next connect.
        self.regenerate_forecasts().await
    }
}

impl PostgresStore {
    /// Best-effort Redis cleanup for holds that left the active state (expired
    /// during this call + the named hold). A cache failure is a warning — PG is
    /// authoritative and the sweep reconciles.
    async fn clear_redis_best_effort(&self, expired: &[Uuid], extra: &[Uuid]) {
        let Some(cache) = &self.redis else { return };
        for hold_id in expired.iter().chain(extra.iter()) {
            if let Err(e) = cache.clear(*hold_id).await {
                tracing::warn!(hold_id = %hold_id, error = %e, "redis hold clear failed");
            }
        }
    }
}

impl PostgresStore {
    /// Full baseline regeneration (replace semantics inside one transaction:
    /// delete `baseline-v1` rows, re-insert planner output chunked like
    /// `seed::insert_chunked`). Runs on every connect and after every
    /// successful flight create/update/swap. Reads only flights/od_pairs —
    /// never writes inventory (D15).
    pub async fn regenerate_forecasts(&self) -> Result<(), StoreError> {
        let flight_rows: Vec<FlightRow> =
            sqlx::query_as(&format!("SELECT {FLIGHT_COLUMNS} FROM flights"))
                .fetch_all(&self.pool)
                .await
                .map_err(|e| StoreError::Internal(e.to_string()))?;
        let mut flights = Vec::with_capacity(flight_rows.len());
        for row in &flight_rows {
            flights.push(row_to_flight(row)?);
        }
        #[derive(FromRow)]
        struct OdPairRow {
            id: Uuid,
            origin: String,
            destination: String,
            via_legs: serde_json::Value,
            is_active: bool,
        }
        let od_rows: Vec<OdPairRow> =
            sqlx::query_as("SELECT id, origin, destination, via_legs, is_active FROM od_pairs")
                .fetch_all(&self.pool)
                .await
                .map_err(|e| StoreError::Internal(e.to_string()))?;
        let pairs: Vec<OdPairData> = od_rows
            .iter()
            .map(|row| {
                let via_legs = row
                    .via_legs
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                OdPairData {
                    id: row.id,
                    origin: row.origin.clone(),
                    destination: row.destination.clone(),
                    via_legs,
                    is_active: row.is_active,
                }
            })
            .collect();

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        sqlx::query("DELETE FROM forecasts WHERE model_version = $1")
            .bind(MODEL_VERSION)
            .execute(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        sqlx::query("DELETE FROM od_forecasts WHERE model_version = $1")
            .bind(MODEL_VERSION)
            .execute(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let Some(as_of) = earliest_as_of(&flights) else {
            tx.commit()
                .await
                .map_err(|e| StoreError::Internal(e.to_string()))?;
            return Ok(());
        };
        let (leg_rows, od_rows) = generate_baseline_forecasts(&flights, &pairs, as_of);

        const FORECASTS_SQL: &str = "
            INSERT INTO forecasts (id, flight_id, forecast_date, cabin, predicted_bookings,
                                   predicted_load_factor, confidence_lower, confidence_upper,
                                   model_version, created_at, updated_at)
            SELECT r.id, r.flight_id, r.forecast_date, r.cabin, r.predicted_bookings,
                   r.predicted_load_factor, r.confidence_lower, r.confidence_upper,
                   r.model_version, r.created_at, r.updated_at
            FROM jsonb_to_recordset($1::jsonb) AS r(
                id uuid, flight_id uuid, forecast_date date, cabin text,
                predicted_bookings integer, predicted_load_factor numeric,
                confidence_lower numeric, confidence_upper numeric,
                model_version text, created_at timestamptz, updated_at timestamptz)
            ON CONFLICT (id) DO UPDATE SET
                flight_id = EXCLUDED.flight_id,
                forecast_date = EXCLUDED.forecast_date,
                cabin = EXCLUDED.cabin,
                predicted_bookings = EXCLUDED.predicted_bookings,
                predicted_load_factor = EXCLUDED.predicted_load_factor,
                confidence_lower = EXCLUDED.confidence_lower,
                confidence_upper = EXCLUDED.confidence_upper,
                model_version = EXCLUDED.model_version,
                created_at = EXCLUDED.created_at,
                updated_at = EXCLUDED.updated_at";

        let leg_json: Vec<serde_json::Value> = leg_rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "id": r.id.to_string(),
                    "flight_id": r.flight_id.to_string(),
                    "forecast_date": r.forecast_date.format("%Y-%m-%d").to_string(),
                    "cabin": r.cabin,
                    "predicted_bookings": r.predicted_bookings,
                    "predicted_load_factor": format!("{:.3}", r.predicted_load_factor),
                    "confidence_lower": format!("{:.3}", r.confidence_lower),
                    "confidence_upper": format!("{:.3}", r.confidence_upper),
                    "model_version": r.model_version,
                    "created_at": r.created_at.to_rfc3339(),
                    "updated_at": r.updated_at.to_rfc3339(),
                })
            })
            .collect();
        for chunk in leg_json.chunks(500) {
            sqlx::query(FORECASTS_SQL)
                .bind(Json(serde_json::Value::Array(chunk.to_vec())))
                .execute(&mut *tx)
                .await
                .map_err(|e| StoreError::Internal(format!("forecast insert failed: {e}")))?;
        }

        const OD_FORECASTS_SQL: &str = "
            INSERT INTO od_forecasts (id, od_pair_id, departure_date, cabin, predicted_pax,
                                      confidence_lower, confidence_upper, model_version,
                                      created_at, updated_at)
            SELECT r.id, r.od_pair_id, r.departure_date, r.cabin, r.predicted_pax,
                   r.confidence_lower, r.confidence_upper, r.model_version,
                   r.created_at, r.updated_at
            FROM jsonb_to_recordset($1::jsonb) AS r(
                id uuid, od_pair_id uuid, departure_date date, cabin text,
                predicted_pax integer, confidence_lower numeric,
                confidence_upper numeric, model_version text,
                created_at timestamptz, updated_at timestamptz)
            ON CONFLICT (id) DO UPDATE SET
                od_pair_id = EXCLUDED.od_pair_id,
                departure_date = EXCLUDED.departure_date,
                cabin = EXCLUDED.cabin,
                predicted_pax = EXCLUDED.predicted_pax,
                confidence_lower = EXCLUDED.confidence_lower,
                confidence_upper = EXCLUDED.confidence_upper,
                model_version = EXCLUDED.model_version,
                created_at = EXCLUDED.created_at,
                updated_at = EXCLUDED.updated_at";

        let od_json: Vec<serde_json::Value> = od_rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "id": r.id.to_string(),
                    "od_pair_id": r.od_pair_id.to_string(),
                    "departure_date": r.departure_date.format("%Y-%m-%d").to_string(),
                    "cabin": r.cabin,
                    "predicted_pax": r.predicted_pax,
                    "confidence_lower": format!("{:.3}", r.confidence_lower),
                    "confidence_upper": format!("{:.3}", r.confidence_upper),
                    "model_version": r.model_version,
                    "created_at": r.created_at.to_rfc3339(),
                    "updated_at": r.updated_at.to_rfc3339(),
                })
            })
            .collect();
        for chunk in od_json.chunks(500) {
            sqlx::query(OD_FORECASTS_SQL)
                .bind(Json(serde_json::Value::Array(chunk.to_vec())))
                .execute(&mut *tx)
                .await
                .map_err(|e| StoreError::Internal(format!("od forecast insert failed: {e}")))?;
        }

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        Ok(())
    }

    async fn ensure_flight_exists(&self, flight_id: Uuid) -> Result<(), StoreError> {
        let exists: Option<Uuid> = sqlx::query_scalar("SELECT id FROM flights WHERE id = $1")
            .bind(flight_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        if exists.is_none() {
            return Err(StoreError::FlightNotFound(flight_id));
        }
        Ok(())
    }

    async fn ensure_ancillary_product(&self, product_id: Uuid) -> Result<(), StoreError> {
        let exists: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM products WHERE id = $1 AND category = 'ancillary' AND lifecycle = 'active'",
        )
        .bind(product_id)
        .fetch_optional(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        if exists.is_none() {
            return Err(StoreError::Invalid(format!(
                "unknown ancillary product {product_id}"
            )));
        }
        Ok(())
    }

    /// Map a cap row to the service-level view. `sold` is the confirmed column
    /// (ancillary units sold are "confirmed" sales against the count cap).
    fn ancillary_cap_from_row(row: &AncillaryCapRow) -> Result<AncillaryCapData, StoreError> {
        let total = u32_of(row.total_capacity)?;
        let blocked = u32_of(row.blocked_seats)?;
        let held = u32_of(row.hold_seats)?;
        let sold = u32_of(row.confirmed_seats)?;
        let available = total.saturating_sub(blocked + held + sold);
        Ok(AncillaryCapData {
            flight_id: row.flight_id,
            cabin: row.cabin.clone(),
            product_id: row.product_id,
            product_code: row.product_code.clone(),
            total_capacity: total,
            available_units: available,
            held_units: held,
            sold_units: sold,
            blocked_units: blocked,
            version: u64_of(row.version)?,
        })
    }

    async fn ancillary_cap_rows(
        &self,
        flight_id: Uuid,
        product_id: Option<Uuid>,
    ) -> Result<Vec<AncillaryCapRow>, StoreError> {
        sqlx::query_as(
            "SELECT r.flight_id, r.cabin, r.product_id, p.code AS product_code, r.total_capacity,
                    r.hold_seats, r.blocked_seats, r.confirmed_seats, r.version
             FROM inventory_records r
             JOIN products p ON p.id = r.product_id
             WHERE r.flight_id = $1 AND r.record_type = 'ancillary_cap'
               AND ($2::uuid IS NULL OR r.product_id = $2)
             ORDER BY r.cabin, p.code",
        )
        .bind(flight_id)
        .bind(product_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))
    }

    async fn lock_ancillary_cap_tx(
        &self,
        tx: &mut sqlx::PgConnection,
        flight_id: &Uuid,
        cabin: &str,
        product_id: Uuid,
    ) -> Result<Option<AncillaryCapRow>, StoreError> {
        sqlx::query_as(
            "SELECT r.flight_id, r.cabin, r.product_id, p.code AS product_code, r.total_capacity,
                    r.hold_seats, r.blocked_seats, r.confirmed_seats, r.version
             FROM inventory_records r
             JOIN products p ON p.id = r.product_id
             WHERE r.flight_id = $1 AND r.cabin = $2 AND r.product_id = $3
               AND r.record_type = 'ancillary_cap'
             FOR UPDATE OF r",
        )
        .bind(flight_id)
        .bind(cabin)
        .bind(product_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))
    }

    /// N3d / Q27=A: eager-open per-cabin ancillary caps for a flight — one
    /// `ancillary_cap` record per cabin × active ancillary product with a
    /// capacity cap. Products without `capacity_cap` get no record (uncapped
    /// until a cap is set; `consume_ancillary` still upserts on first sale).
    /// Idempotent via the partial unique index on (flight_id, cabin,
    /// product_id) WHERE record_type = 'ancillary_cap'.
    async fn open_ancillary_caps_tx(
        &self,
        tx: &mut sqlx::PgConnection,
        flight_id: Uuid,
        cabins: &[String],
    ) -> Result<(), StoreError> {
        #[derive(sqlx::FromRow)]
        struct AncillaryProduct {
            id: Uuid,
            capacity_cap: i32,
        }
        let products: Vec<AncillaryProduct> = sqlx::query_as(
            "SELECT id, capacity_cap FROM products
             WHERE category = 'ancillary' AND capacity_cap IS NOT NULL AND lifecycle = 'active'
             ORDER BY id",
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(format!("load ancillary products failed: {e}")))?;

        for cabin in cabins {
            for product in &products {
                sqlx::query(
                    "INSERT INTO inventory_records (id, flight_id, cabin, record_type, attribute_combination, product_id, total_capacity, available_seats, hold_seats, blocked_seats, confirmed_seats, version)
                     VALUES ($1, $2, $3, 'ancillary_cap', NULL, $4, $5, $5, 0, 0, 0, 1)
                     ON CONFLICT (flight_id, cabin, product_id) WHERE record_type = 'ancillary_cap' DO NOTHING",
                )
                .bind(Uuid::new_v4())
                .bind(flight_id)
                .bind(cabin)
                .bind(product.id)
                .bind(product.capacity_cap.max(0))
                .execute(&mut *tx)
                .await
                .map_err(|e| {
                    StoreError::Internal(format!("open ancillary cap failed: {e}"))
                })?;
            }
        }
        Ok(())
    }

    /// N3c sweeper (run periodically by `main`). Reconciles the Redis TTL cache
    /// against Postgres (the source of truth):
    /// 1. expire overdue holds (emits `inventory.hold.expired`, clears mirrors);
    /// 2. re-mirror active holds missing from Redis (safe after a Redis restart);
    /// 3. delete stale Redis keys whose holds are no longer active.
    pub async fn sweep_holds(&self) -> Result<SweepReport, StoreError> {
        let now = Utc::now();
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        let expired = self.expire_due_tx(&mut tx, now).await?;
        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let Some(cache) = &self.redis else {
            return Ok(SweepReport {
                expired: expired.len() as u32,
                re_mirrored: 0,
                orphans_cleaned: 0,
            });
        };
        for hold_id in &expired {
            if let Err(e) = cache.clear(*hold_id).await {
                tracing::warn!(hold_id = %hold_id, error = %e, "sweep redis clear failed");
            }
        }

        // Re-mirror active holds missing from Redis.
        let active: Vec<HoldRow> = sqlx::query_as(
            "SELECT id, seats, status, expires_at, created_by_order FROM seat_holds WHERE status = 'active'",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        let mut re_mirrored = 0u32;
        for row in active {
            let missing = match cache.ttl(row.id).await {
                Ok(None) => true,
                Ok(Some(_)) => false,
                Err(e) => {
                    tracing::warn!(hold_id = %row.id, error = %e, "sweep ttl check failed");
                    true
                }
            };
            if missing {
                if let Ok(Some(record)) = self.hold_record(row.id).await {
                    if cache.mirror(&record).await.is_ok() {
                        re_mirrored += 1;
                    }
                }
            }
        }

        // Delete stale Redis keys whose holds are no longer active.
        let mut orphans_cleaned = 0u32;
        if let Ok(redis_ids) = cache.scan_hold_ids().await {
            if !redis_ids.is_empty() {
                let active_in_pg: Vec<Uuid> = sqlx::query_scalar(
                    "SELECT id FROM seat_holds WHERE id = ANY($1) AND status = 'active'",
                )
                .bind(&redis_ids)
                .fetch_all(&self.pool)
                .await
                .map_err(|e| StoreError::Internal(e.to_string()))?;
                let active_set: std::collections::HashSet<Uuid> =
                    active_in_pg.into_iter().collect();
                for id in redis_ids {
                    if !active_set.contains(&id) {
                        if cache.clear(id).await.is_ok() {
                            orphans_cleaned += 1;
                        }
                    }
                }
            }
        }

        Ok(SweepReport {
            expired: expired.len() as u32,
            re_mirrored,
            orphans_cleaned,
        })
    }

    async fn guardrails_get(&self) -> Result<Vec<GuardrailRecord>, StoreError> {
        #[derive(FromRow)]
        struct GuardrailRow {
            id: Uuid,
            scope_type: String,
            scope_ref: Option<Uuid>,
            capacity_cap_pct: i32,
            rate_limit_minutes: i32,
            lock_state: String,
            locked_by: Option<Uuid>,
            circuit_breaker_threshold: Option<serde_json::Value>,
        }
        let rows: Vec<GuardrailRow> = sqlx::query_as(
            "SELECT id, scope_type, scope_ref, capacity_cap_pct, rate_limit_minutes, lock_state, locked_by, circuit_breaker_threshold
             FROM guardrail_configs ORDER BY scope_type, id",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        rows.into_iter()
            .map(|row| {
                Ok(GuardrailRecord {
                    id: Some(row.id),
                    scope_type: row.scope_type,
                    scope_ref: row.scope_ref,
                    capacity_cap_pct: u32_of(row.capacity_cap_pct)?,
                    rate_limit_minutes: u32_of(row.rate_limit_minutes)?,
                    lock_state: row.lock_state,
                    locked_by: row.locked_by,
                    circuit_breaker_threshold: row
                        .circuit_breaker_threshold
                        .unwrap_or(serde_json::Value::Null),
                })
            })
            .collect()
    }

    async fn guardrails_put(
        &self,
        configs: Vec<GuardrailRecord>,
    ) -> Result<Vec<GuardrailRecord>, StoreError> {
        for config in configs {
            let id = config.id.unwrap_or_else(Uuid::new_v4);
            sqlx::query(
                "INSERT INTO guardrail_configs (id, scope_type, scope_ref, capacity_cap_pct, rate_limit_minutes, lock_state, locked_by, circuit_breaker_threshold)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                 ON CONFLICT (id) DO UPDATE SET
                   scope_type = EXCLUDED.scope_type,
                   scope_ref = EXCLUDED.scope_ref,
                   capacity_cap_pct = EXCLUDED.capacity_cap_pct,
                   rate_limit_minutes = EXCLUDED.rate_limit_minutes,
                   lock_state = EXCLUDED.lock_state,
                   locked_by = EXCLUDED.locked_by,
                   circuit_breaker_threshold = EXCLUDED.circuit_breaker_threshold,
                   version = guardrail_configs.version + 1",
            )
            .bind(id)
            .bind(&config.scope_type)
            .bind(config.scope_ref)
            .bind(config.capacity_cap_pct as i32)
            .bind(config.rate_limit_minutes as i32)
            .bind(&config.lock_state)
            .bind(config.locked_by)
            .bind(Json(config.circuit_breaker_threshold))
            .execute(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        }
        self.guardrails_get().await
    }

    // -- AI Recommendations implementation ------------------------------------

    async fn submit_recommendation(
        &self,
        req: RecommendationRequest,
    ) -> Result<AIRecommendation, StoreError> {
        if req.delta == 0 {
            return Err(StoreError::Invalid("delta must be non-zero".to_string()));
        }

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        self.expire_due_tx(&mut tx, Utc::now()).await?;

        // Validate flight exists
        let flight_row: Option<FlightRow> = sqlx::query_as(&format!(
            "SELECT {FLIGHT_COLUMNS} FROM flights WHERE id = $1 FOR UPDATE"
        ))
        .bind(req.flight_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        if flight_row.is_none() {
            return Err(StoreError::FlightNotFound(req.flight_id));
        }

        // Validate cabin exists for this flight
        let cabin_row: Option<FlightRow> = sqlx::query_as(&format!(
            "SELECT {FLIGHT_COLUMNS} FROM flights WHERE id = $1 AND total_seats ? $2 FOR UPDATE"
        ))
        .bind(req.flight_id)
        .bind(&req.cabin)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        if cabin_row.is_none() {
            return Err(StoreError::CabinNotFound {
                cabin: req.cabin.clone(),
                flight_id: req.flight_id,
            });
        }

        // Validate record_id exists and is a bucket (not pool)
        let record_row: Option<RecordRow> = sqlx::query_as(
            "SELECT id, flight_id, cabin, record_type, attribute_combination, total_capacity, blocked_seats, hold_seats, confirmed_seats, version
             FROM inventory_records WHERE flight_id = $1 AND cabin = $2 AND id = $3 AND record_type = 'bucket' FOR UPDATE"
        )
        .bind(req.flight_id)
        .bind(&req.cabin)
        .bind(req.record_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        let record_row = record_row.ok_or_else(|| {
            StoreError::Invalid(format!(
                "unknown bucket record {} for flight {} cabin {}",
                req.record_id, req.flight_id, req.cabin
            ))
        })?;

        // Get guardrails
        let guardrails = self.guardrails_get().await?;
        let now = Utc::now();

        // Find recent auto_applied for rate limit
        let recent_auto_applied: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT applied_at FROM ai_recommendations
             WHERE status = 'auto_applied'
               AND (scope->>'flight_id')::uuid = $1
             ORDER BY applied_at DESC LIMIT 1",
        )
        .bind(req.flight_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        // Resolve config for circuit breaker scope
        let resolved = crate::recommendations::resolve_guardrail_config(
            &guardrails,
            req.flight_id,
            &req.cabin,
            req.record_id,
        );

        // Count trailing hour auto_applied for circuit breaker
        let trailing_hour_cutoff = now - Duration::hours(1);
        let trailing_hour_auto_applied_count: i64 = match resolved.scope_type.as_str() {
            "network" => sqlx::query_scalar(
                "SELECT COUNT(*) FROM ai_recommendations
                 WHERE status = 'auto_applied'
                   AND applied_at > $1",
            )
            .bind(trailing_hour_cutoff)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?,
            "flight" => {
                let flight_id = resolved.scope_ref.unwrap();
                sqlx::query_scalar(
                    "SELECT COUNT(*) FROM ai_recommendations
                     WHERE status = 'auto_applied'
                       AND applied_at > $1
                       AND (scope->>'flight_id')::uuid = $2",
                )
                .bind(trailing_hour_cutoff)
                .bind(flight_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| StoreError::Internal(e.to_string()))?
            }
            "cabin" => {
                let cabin = &req.cabin;
                sqlx::query_scalar(
                    "SELECT COUNT(*) FROM ai_recommendations
                     WHERE status = 'auto_applied'
                       AND applied_at > $1
                       AND scope->>'cabin' = $2",
                )
                .bind(trailing_hour_cutoff)
                .bind(cabin)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| StoreError::Internal(e.to_string()))?
            }
            "bucket" => {
                let record_id = resolved.scope_ref.unwrap();
                sqlx::query_scalar(
                    "SELECT COUNT(*) FROM ai_recommendations
                     WHERE status = 'auto_applied'
                       AND applied_at > $1
                       AND (scope->>'record_id')::uuid = $2",
                )
                .bind(trailing_hour_cutoff)
                .bind(record_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| StoreError::Internal(e.to_string()))?
            }
            _ => 0,
        };

        // Load world for evaluation
        let (world, _snapshot) = self.load_world(&mut tx, &[req.flight_id]).await?;

        let eval = crate::recommendations::evaluate_all_controls(
            &guardrails,
            req.flight_id,
            &req.cabin,
            req.record_id,
            req.delta,
            recent_auto_applied,
            trailing_hour_auto_applied_count as u32,
            now,
            &world,
        )?;

        let scope = crate::recommendations::build_scope(req.flight_id, &req.cabin, req.record_id);
        let proposed_change =
            crate::recommendations::build_proposed_change(req.record_id, req.delta);
        let before_state = crate::recommendations::build_before_state(
            &eval.bucket_snapshot,
            req.flight_id,
            &req.cabin,
        );

        let status = if eval.floor_failed {
            RecommendationStatus::Rejected
        } else if eval.any_other_failed {
            RecommendationStatus::Pending
        } else {
            RecommendationStatus::AutoApplied
        };

        let mut after_state = serde_json::json!({});
        let mut applied_at = None;

        if status == RecommendationStatus::AutoApplied {
            // Apply capacity change in same transaction
            let new_pool_capacity =
                (eval.bucket_snapshot.pool_capacity as i64 - req.delta as i64) as i32;
            let result = sqlx::query(
                "UPDATE inventory_records
                 SET total_capacity = $2,
                     available_seats = $2 - (blocked_seats + hold_seats + confirmed_seats),
                     version = version + 1,
                     last_updated = now()
                 WHERE flight_id = $1 AND cabin = $3 AND record_type = 'pool'",
            )
            .bind(req.flight_id)
            .bind(new_pool_capacity)
            .bind(&req.cabin)
            .execute(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
            if result.rows_affected() != 1 {
                return Err(StoreError::Internal(format!(
                    "expected exactly one pool record for flight {} cabin {}",
                    req.flight_id, req.cabin
                )));
            }

            let new_bucket_capacity =
                (eval.bucket_snapshot.bucket_capacity as i64 + req.delta as i64) as i32;
            let result = sqlx::query(
                "UPDATE inventory_records
                 SET total_capacity = $2,
                     available_seats = $2 - (blocked_seats + hold_seats + confirmed_seats),
                     version = version + 1,
                     last_updated = now()
                 WHERE id = $1",
            )
            .bind(req.record_id)
            .bind(new_bucket_capacity)
            .execute(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
            if result.rows_affected() != 1 {
                return Err(StoreError::Internal(format!(
                    "expected exactly one bucket record {}",
                    req.record_id
                )));
            }

            // Get updated committed for after_state
            let bucket_row: RecordRow = sqlx::query_as(
                "SELECT id, flight_id, cabin, record_type, attribute_combination, total_capacity, blocked_seats, hold_seats, confirmed_seats, version
                 FROM inventory_records WHERE id = $1"
            )
            .bind(req.record_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

            let pool_row: RecordRow = sqlx::query_as(
                "SELECT id, flight_id, cabin, record_type, attribute_combination, total_capacity, blocked_seats, hold_seats, confirmed_seats, version
                 FROM inventory_records WHERE flight_id = $1 AND cabin = $2 AND record_type = 'pool'"
            )
            .bind(req.flight_id)
            .bind(&req.cabin)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

            let bucket_committed =
                bucket_row.blocked_seats + bucket_row.hold_seats + bucket_row.confirmed_seats;
            let pool_committed =
                pool_row.blocked_seats + pool_row.hold_seats + pool_row.confirmed_seats;

            after_state = crate::recommendations::build_after_state(
                new_bucket_capacity as u32,
                new_pool_capacity as u32,
                bucket_committed as u32,
                pool_committed as u32,
                &eval.bucket_snapshot,
                req.flight_id,
                &req.cabin,
            );
            applied_at = Some(now);
        }

        let recommendation = AIRecommendation {
            id: Uuid::new_v4(),
            scope,
            proposed_change,
            before_state,
            after_state,
            status,
            guardrail_checks: eval.checks,
            model_version: req.model_version,
            created_at: now,
            updated_at: now,
            applied_at,
            applied_by: None,
        };

        // Insert recommendation
        sqlx::query(
            "INSERT INTO ai_recommendations (id, scope, proposed_change, before_state, after_state, status, guardrail_checks, model_version, created_at, updated_at, applied_at, applied_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)"
        )
        .bind(recommendation.id)
        .bind(Json(recommendation.scope.clone()))
        .bind(Json(recommendation.proposed_change.clone()))
        .bind(Json(recommendation.before_state.clone()))
        .bind(Json(recommendation.after_state.clone()))
        .bind(recommendation.status.as_str())
        .bind(Json(serde_json::to_value(&recommendation.guardrail_checks).unwrap()))
        .bind(&recommendation.model_version)
        .bind(recommendation.created_at)
        .bind(recommendation.updated_at)
        .bind(recommendation.applied_at)
        .bind(recommendation.applied_by)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        Ok(recommendation)
    }

    async fn list_recommendations(
        &self,
        query: &RecommendationListQuery,
    ) -> Result<AIRecommendationPage, StoreError> {
        let limit = query.limit.unwrap_or(50).clamp(1, 200);
        let offset: i64 = match query.cursor.as_deref() {
            Some(cursor) => cursor.parse().map_err(|_| {
                StoreError::Invalid(format!("cursor '{cursor}' is not a valid offset"))
            })?,
            None => 0,
        };
        if offset < 0 {
            return Err(StoreError::Invalid(
                "cursor must be a non-negative offset".to_string(),
            ));
        }

        let status_filter = query.status.map(|s| s.as_str().to_string());

        #[derive(FromRow)]
        struct RecRow {
            id: Uuid,
            scope: Json<serde_json::Value>,
            proposed_change: Json<serde_json::Value>,
            before_state: Json<serde_json::Value>,
            after_state: Json<serde_json::Value>,
            status: String,
            guardrail_checks: Json<serde_json::Value>,
            model_version: Option<String>,
            created_at: DateTime<Utc>,
            updated_at: DateTime<Utc>,
            applied_at: Option<DateTime<Utc>>,
            applied_by: Option<Uuid>,
        }

        let rows: Vec<RecRow> = sqlx::query_as(
            "SELECT id, scope, proposed_change, before_state, after_state, status, guardrail_checks, model_version, created_at, updated_at, applied_at, applied_by
             FROM ai_recommendations
             WHERE ($1::text IS NULL OR status = $1)
             ORDER BY created_at DESC, id DESC
             OFFSET $2 LIMIT $3"
        )
        .bind(status_filter)
        .bind(offset)
        .bind(limit + 1)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let mut items: Vec<AIRecommendation> = rows
            .into_iter()
            .filter_map(|row| {
                let status = match row.status.as_str() {
                    "pending" => RecommendationStatus::Pending,
                    "auto_applied" => RecommendationStatus::AutoApplied,
                    "approved" => RecommendationStatus::Approved,
                    "rejected" => RecommendationStatus::Rejected,
                    "rolled_back" => RecommendationStatus::RolledBack,
                    _ => return None,
                };
                let checks: Vec<GuardrailCheck> =
                    serde_json::from_value(row.guardrail_checks.0).unwrap_or_default();
                Some(AIRecommendation {
                    id: row.id,
                    scope: row.scope.0,
                    proposed_change: row.proposed_change.0,
                    before_state: row.before_state.0,
                    after_state: row.after_state.0,
                    status,
                    guardrail_checks: checks,
                    model_version: row.model_version,
                    created_at: row.created_at,
                    updated_at: row.updated_at,
                    applied_at: row.applied_at,
                    applied_by: row.applied_by,
                })
            })
            .collect();

        let has_more = items.len() > limit as usize;
        let next_cursor = if has_more {
            Some((offset + limit).to_string())
        } else {
            None
        };
        items.truncate(limit as usize);

        Ok(AIRecommendationPage { items, next_cursor })
    }

    async fn approve_recommendation(&self, id: Uuid) -> Result<AIRecommendation, StoreError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        // Lock the recommendation row
        #[derive(FromRow)]
        struct RecRow {
            id: Uuid,
            scope: Json<serde_json::Value>,
            proposed_change: Json<serde_json::Value>,
            before_state: Json<serde_json::Value>,
            after_state: Json<serde_json::Value>,
            status: String,
            guardrail_checks: Json<serde_json::Value>,
            model_version: Option<String>,
            created_at: DateTime<Utc>,
            updated_at: DateTime<Utc>,
            applied_at: Option<DateTime<Utc>>,
            applied_by: Option<Uuid>,
        }
        let rec_row: Option<RecRow> = sqlx::query_as(
            "SELECT id, scope, proposed_change, before_state, after_state, status, guardrail_checks, model_version, created_at, updated_at, applied_at, applied_by
             FROM ai_recommendations WHERE id = $1 FOR UPDATE"
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let mut rec_row = rec_row.ok_or(StoreError::RecommendationNotFound(id))?;

        let status = match rec_row.status.as_str() {
            "pending" => RecommendationStatus::Pending,
            "auto_applied" => RecommendationStatus::AutoApplied,
            "approved" => RecommendationStatus::Approved,
            "rejected" => RecommendationStatus::Rejected,
            "rolled_back" => RecommendationStatus::RolledBack,
            _ => {
                return Err(StoreError::Internal(
                    "invalid recommendation status".to_string(),
                ))
            }
        };

        if status != RecommendationStatus::Pending {
            return Err(StoreError::Conflict(
                "only pending recommendations can be approved".to_string(),
            ));
        }

        // Extract details
        let flight_id = rec_row
            .scope
            .0
            .get("flight_id")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| StoreError::Invalid("invalid scope flight_id".to_string()))?;
        let cabin = rec_row
            .scope
            .0
            .get("cabin")
            .and_then(|v| v.as_str())
            .ok_or_else(|| StoreError::Invalid("invalid scope cabin".to_string()))?
            .to_string();
        let record_id = rec_row
            .scope
            .0
            .get("record_id")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| StoreError::Invalid("invalid scope record_id".to_string()))?;
        let delta = rec_row
            .proposed_change
            .0
            .get("delta")
            .and_then(|v| v.as_i64())
            .ok_or_else(|| StoreError::Invalid("invalid proposed_change delta".to_string()))?
            as i32;

        // Load world and check floor
        self.expire_due_tx(&mut tx, Utc::now()).await?;
        let (world, _snapshot) = self.load_world(&mut tx, &[flight_id]).await?;
        let bucket_snapshot =
            crate::recommendations::find_bucket_and_pool(&world, flight_id, &cabin, record_id)?;

        // Compute candidate capacities in i64, check for overflow/negative before casting
        let new_bucket_i64 = bucket_snapshot.bucket_capacity as i64 + delta as i64;
        let new_pool_i64 = bucket_snapshot.pool_capacity as i64 - delta as i64;
        let new_bucket_capacity = u32::try_from(new_bucket_i64)
            .map_err(|_| StoreError::Invalid("new bucket capacity out of range".to_string()))?;
        let new_pool_capacity = u32::try_from(new_pool_i64)
            .map_err(|_| StoreError::Invalid("new pool capacity out of range".to_string()))?;

        // Build pre-apply snapshot (rebased on current capacities) for before_state
        let pre_apply_bucket_capacity = bucket_snapshot.bucket_capacity;
        let pre_apply_pool_capacity = bucket_snapshot.pool_capacity;
        let pre_apply_before_state = crate::recommendations::build_before_state(
            &crate::recommendations::BucketSnapshot {
                bucket_record_id: bucket_snapshot.bucket_record_id,
                bucket_capacity: pre_apply_bucket_capacity,
                bucket_committed: bucket_snapshot.bucket_committed,
                pool_record_id: bucket_snapshot.pool_record_id,
                pool_capacity: pre_apply_pool_capacity,
                pool_committed: bucket_snapshot.pool_committed,
                cabin_total: bucket_snapshot.cabin_total,
            },
            flight_id,
            &cabin,
        );

        // Floor re-check using checked i64 values
        let floor_ok = crate::recommendations::check_floor_at_apply(
            &world,
            flight_id,
            &cabin,
            record_id,
            new_bucket_capacity,
            new_pool_capacity,
        )?;

        if !floor_ok {
            return Err(StoreError::Conflict(
                "floor invariant violated at apply time".to_string(),
            ));
        }

        // Apply capacity change
        let result = sqlx::query(
            "UPDATE inventory_records
             SET total_capacity = $2,
                 available_seats = $2 - (blocked_seats + hold_seats + confirmed_seats),
                 version = version + 1,
                 last_updated = now()
             WHERE flight_id = $1 AND cabin = $3 AND record_type = 'pool'",
        )
        .bind(flight_id)
        .bind(new_pool_capacity as i32)
        .bind(&cabin)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        if result.rows_affected() != 1 {
            return Err(StoreError::Internal(format!(
                "expected exactly one pool record for flight {} cabin {}",
                flight_id, cabin
            )));
        }

        let result = sqlx::query(
            "UPDATE inventory_records
             SET total_capacity = $2,
                 available_seats = $2 - (blocked_seats + hold_seats + confirmed_seats),
                 version = version + 1,
                 last_updated = now()
             WHERE id = $1",
        )
        .bind(record_id)
        .bind(new_bucket_capacity as i32)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        if result.rows_affected() != 1 {
            return Err(StoreError::Internal(format!(
                "expected exactly one bucket record {}",
                record_id
            )));
        }

        // Get updated committed for after_state
        let bucket_row: RecordRow = sqlx::query_as(
            "SELECT id, flight_id, cabin, record_type, attribute_combination, total_capacity, blocked_seats, hold_seats, confirmed_seats, version
             FROM inventory_records WHERE id = $1"
        )
        .bind(record_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let pool_row: RecordRow = sqlx::query_as(
            "SELECT id, flight_id, cabin, record_type, attribute_combination, total_capacity, blocked_seats, hold_seats, confirmed_seats, version
             FROM inventory_records WHERE flight_id = $1 AND cabin = $2 AND record_type = 'pool'"
        )
        .bind(flight_id)
        .bind(&cabin)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let bucket_committed =
            bucket_row.blocked_seats + bucket_row.hold_seats + bucket_row.confirmed_seats;
        let pool_committed =
            pool_row.blocked_seats + pool_row.hold_seats + pool_row.confirmed_seats;

        let now = Utc::now();
        let after_state = crate::recommendations::build_after_state(
            new_bucket_capacity,
            new_pool_capacity,
            bucket_committed as u32,
            pool_committed as u32,
            &bucket_snapshot,
            flight_id,
            &cabin,
        );

        // Update recommendation with refreshed before_state and new after_state
        sqlx::query(
            "UPDATE ai_recommendations
             SET status = 'approved', before_state = $2, after_state = $3, updated_at = $4, applied_at = $4
             WHERE id = $1",
        )
        .bind(id)
        .bind(Json(pre_apply_before_state.clone()))
        .bind(Json(after_state.clone()))
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let checks: Vec<GuardrailCheck> =
            serde_json::from_value(rec_row.guardrail_checks.0).unwrap_or_default();

        Ok(AIRecommendation {
            id: rec_row.id,
            scope: rec_row.scope.0,
            proposed_change: rec_row.proposed_change.0,
            before_state: pre_apply_before_state,
            after_state,
            status: RecommendationStatus::Approved,
            guardrail_checks: checks,
            model_version: rec_row.model_version,
            created_at: rec_row.created_at,
            updated_at: now,
            applied_at: Some(now),
            applied_by: None,
        })
    }

    async fn reject_recommendation(&self, id: Uuid) -> Result<AIRecommendation, StoreError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        #[derive(FromRow)]
        struct RecRow {
            id: Uuid,
            scope: Json<serde_json::Value>,
            proposed_change: Json<serde_json::Value>,
            before_state: Json<serde_json::Value>,
            after_state: Json<serde_json::Value>,
            status: String,
            guardrail_checks: Json<serde_json::Value>,
            model_version: Option<String>,
            created_at: DateTime<Utc>,
            updated_at: DateTime<Utc>,
            applied_at: Option<DateTime<Utc>>,
            applied_by: Option<Uuid>,
        }
        let rec_row: Option<RecRow> = sqlx::query_as(
            "SELECT id, scope, proposed_change, before_state, after_state, status, guardrail_checks, model_version, created_at, updated_at, applied_at, applied_by
             FROM ai_recommendations WHERE id = $1 FOR UPDATE"
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let mut rec_row = rec_row.ok_or(StoreError::RecommendationNotFound(id))?;

        let status = match rec_row.status.as_str() {
            "pending" => RecommendationStatus::Pending,
            "auto_applied" => RecommendationStatus::AutoApplied,
            "approved" => RecommendationStatus::Approved,
            "rejected" => RecommendationStatus::Rejected,
            "rolled_back" => RecommendationStatus::RolledBack,
            _ => {
                return Err(StoreError::Internal(
                    "invalid recommendation status".to_string(),
                ))
            }
        };

        if status != RecommendationStatus::Pending {
            return Err(StoreError::Conflict(
                "only pending recommendations can be rejected".to_string(),
            ));
        }

        let now = Utc::now();
        sqlx::query(
            "UPDATE ai_recommendations SET status = 'rejected', updated_at = $2 WHERE id = $1",
        )
        .bind(id)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let checks: Vec<GuardrailCheck> =
            serde_json::from_value(rec_row.guardrail_checks.0).unwrap_or_default();

        Ok(AIRecommendation {
            id: rec_row.id,
            scope: rec_row.scope.0,
            proposed_change: rec_row.proposed_change.0,
            before_state: rec_row.before_state.0,
            after_state: rec_row.after_state.0,
            status: RecommendationStatus::Rejected,
            guardrail_checks: checks,
            model_version: rec_row.model_version,
            created_at: rec_row.created_at,
            updated_at: now,
            applied_at: rec_row.applied_at,
            applied_by: rec_row.applied_by,
        })
    }

    async fn rollback_recommendation(&self, id: Uuid) -> Result<AIRecommendation, StoreError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        #[derive(FromRow)]
        struct RecRow {
            id: Uuid,
            scope: Json<serde_json::Value>,
            proposed_change: Json<serde_json::Value>,
            before_state: Json<serde_json::Value>,
            after_state: Json<serde_json::Value>,
            status: String,
            guardrail_checks: Json<serde_json::Value>,
            model_version: Option<String>,
            created_at: DateTime<Utc>,
            updated_at: DateTime<Utc>,
            applied_at: Option<DateTime<Utc>>,
            applied_by: Option<Uuid>,
        }
        let rec_row: Option<RecRow> = sqlx::query_as(
            "SELECT id, scope, proposed_change, before_state, after_state, status, guardrail_checks, model_version, created_at, updated_at, applied_at, applied_by
             FROM ai_recommendations WHERE id = $1 FOR UPDATE"
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let mut rec_row = rec_row.ok_or(StoreError::RecommendationNotFound(id))?;

        let status = match rec_row.status.as_str() {
            "pending" => RecommendationStatus::Pending,
            "auto_applied" => RecommendationStatus::AutoApplied,
            "approved" => RecommendationStatus::Approved,
            "rejected" => RecommendationStatus::Rejected,
            "rolled_back" => RecommendationStatus::RolledBack,
            _ => {
                return Err(StoreError::Internal(
                    "invalid recommendation status".to_string(),
                ))
            }
        };

        if !matches!(
            status,
            RecommendationStatus::AutoApplied | RecommendationStatus::Approved
        ) {
            return Err(StoreError::Conflict(
                "only auto_applied or approved recommendations can be rolled back".to_string(),
            ));
        }

        // Extract before_state
        let flight_id = rec_row
            .before_state
            .0
            .get("flight_id")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| StoreError::Invalid("invalid before_state flight_id".to_string()))?;
        let cabin = rec_row
            .before_state
            .0
            .get("cabin")
            .and_then(|v| v.as_str())
            .ok_or_else(|| StoreError::Invalid("invalid before_state cabin".to_string()))?
            .to_string();
        let record_id = rec_row
            .before_state
            .0
            .get("record_id")
            .and_then(|v| v.as_str())
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| StoreError::Invalid("invalid before_state record_id".to_string()))?;
        let before_bucket_capacity = rec_row
            .before_state
            .0
            .get("bucket_capacity")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| {
                StoreError::Invalid("invalid before_state bucket_capacity".to_string())
            })? as u32;
        let before_pool_capacity = rec_row
            .before_state
            .0
            .get("pool_capacity")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| StoreError::Invalid("invalid before_state pool_capacity".to_string()))?
            as u32;

        // Check floor
        self.expire_due_tx(&mut tx, Utc::now()).await?;
        let (world, _snapshot) = self.load_world(&mut tx, &[flight_id]).await?;

        let floor_ok = crate::recommendations::check_floor_at_apply(
            &world,
            flight_id,
            &cabin,
            record_id,
            before_bucket_capacity,
            before_pool_capacity,
        )?;

        if !floor_ok {
            return Err(StoreError::Conflict(
                "floor invariant would be violated on rollback".to_string(),
            ));
        }

        // Rollback capacity change
        let result = sqlx::query(
            "UPDATE inventory_records
             SET total_capacity = $2,
                 available_seats = $2 - (blocked_seats + hold_seats + confirmed_seats),
                 version = version + 1,
                 last_updated = now()
             WHERE flight_id = $1 AND cabin = $3 AND record_type = 'pool'",
        )
        .bind(flight_id)
        .bind(before_pool_capacity as i32)
        .bind(&cabin)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        if result.rows_affected() != 1 {
            return Err(StoreError::Internal(format!(
                "expected exactly one pool record for flight {} cabin {}",
                flight_id, cabin
            )));
        }

        let result = sqlx::query(
            "UPDATE inventory_records
             SET total_capacity = $2,
                 available_seats = $2 - (blocked_seats + hold_seats + confirmed_seats),
                 version = version + 1,
                 last_updated = now()
             WHERE id = $1",
        )
        .bind(record_id)
        .bind(before_bucket_capacity as i32)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        if result.rows_affected() != 1 {
            return Err(StoreError::Internal(format!(
                "expected exactly one bucket record {}",
                record_id
            )));
        }

        let now = Utc::now();
        sqlx::query(
            "UPDATE ai_recommendations
             SET status = 'rolled_back', after_state = $2, updated_at = $3
             WHERE id = $1",
        )
        .bind(id)
        .bind(Json(rec_row.before_state.0.clone()))
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;

        let before_state = rec_row.before_state.0.clone();
        let checks: Vec<GuardrailCheck> =
            serde_json::from_value(rec_row.guardrail_checks.0).unwrap_or_default();

        Ok(AIRecommendation {
            id: rec_row.id,
            scope: rec_row.scope.0,
            proposed_change: rec_row.proposed_change.0,
            before_state: before_state.clone(),
            after_state: before_state,
            status: RecommendationStatus::RolledBack,
            guardrail_checks: checks,
            model_version: rec_row.model_version,
            created_at: rec_row.created_at,
            updated_at: now,
            applied_at: rec_row.applied_at,
            applied_by: rec_row.applied_by,
        })
    }

    async fn list_flights(&self, query: &FlightListQuery) -> Result<FlightPage, StoreError> {
        let limit = query.limit.unwrap_or(50).clamp(1, 500);
        let offset: i64 = match query.cursor.as_deref() {
            Some(cursor) => cursor.parse().map_err(|_| {
                StoreError::Invalid(format!("cursor '{cursor}' is not a valid offset"))
            })?,
            None => 0,
        };
        if offset < 0 {
            return Err(StoreError::Invalid(
                "cursor must be a non-negative offset".to_string(),
            ));
        }
        // Fetch limit+1 to decide `next_cursor` without a COUNT query.
        let rows: Vec<FlightRow> = sqlx::query_as(&format!(
            "SELECT {FLIGHT_COLUMNS} FROM flights
             WHERE ($1::date IS NULL OR departure_date >= $1)
               AND ($2::date IS NULL OR departure_date <= $2)
               AND ($3::text IS NULL OR status = $3)
               AND ($4::text IS NULL OR departure_airport = $4)
               AND ($5::text IS NULL OR arrival_airport = $5)
             ORDER BY departure_date, departure_time, flight_number, id
             OFFSET $6 LIMIT $7"
        ))
        .bind(query.date_from)
        .bind(query.date_to)
        .bind(query.status.clone())
        .bind(query.origin.clone())
        .bind(query.destination.clone())
        .bind(offset)
        .bind(limit + 1)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;

        let has_more = rows.len() as i64 > limit;
        let mut items = Vec::with_capacity(rows.len().min(limit as usize));
        for row in rows.into_iter().take(limit as usize) {
            items.push(row_to_flight(&row)?);
        }
        Ok(FlightPage {
            items,
            next_cursor: if has_more {
                Some((offset + limit).to_string())
            } else {
                None
            },
        })
    }

    async fn get_flight(&self, flight_id: Uuid) -> Result<Option<FlightData>, StoreError> {
        let row: Option<FlightRow> = sqlx::query_as(&format!(
            "SELECT {FLIGHT_COLUMNS} FROM flights WHERE id = $1"
        ))
        .bind(flight_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| StoreError::Internal(e.to_string()))?;
        row.as_ref().map(row_to_flight).transpose()
    }

    async fn create_flight(&self, req: FlightCreateData) -> Result<FlightData, StoreError> {
        validate_flight_create(&req)?;
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        let flight_id = Uuid::new_v4();
        let total_seats = Json(
            serde_json::to_value(&req.total_seats)
                .map_err(|e| StoreError::Internal(e.to_string()))?,
        );
        let row: FlightRow = sqlx::query_as(&format!(
            "INSERT INTO flights (id, flight_number, departure_date, departure_airport, arrival_airport, departure_time, arrival_time, aircraft_type, total_seats, status)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'scheduled')
             RETURNING {FLIGHT_COLUMNS}"
        ))
        .bind(flight_id)
        .bind(&req.flight_number)
        .bind(req.departure_date)
        .bind(&req.departure_airport)
        .bind(&req.arrival_airport)
        .bind(req.departure_time)
        .bind(req.arrival_time)
        .bind(&req.aircraft_type)
        .bind(total_seats)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(format!("flight insert failed: {e}")))?;

        // Open Model C inventory (buckets + pool per cabin) in the same
        // transaction — a flight never exists without its inventory layout.
        for (cabin, cabin_total) in &req.total_seats {
            self.open_cabin_records_tx(&mut tx, flight_id, cabin, *cabin_total)
                .await?;
        }
        // N3d / Q27=A: eager-opening of the per-cabin ancillary count caps in
        // the same transaction (mirrors MemoryStore::create_flight), so a
        // fresh flight is immediately sellable for ancillaries too.
        let cabins: Vec<String> = req.total_seats.keys().cloned().collect();
        self.open_ancillary_caps_tx(&mut tx, flight_id, &cabins)
            .await?;
        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        self.regenerate_forecasts().await?;
        row_to_flight(&row)
    }

    async fn update_flight(
        &self,
        flight_id: Uuid,
        req: FlightCreateData,
    ) -> Result<FlightData, StoreError> {
        validate_flight_create(&req)?;
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        let existing = self.lock_flight_row(&mut tx, flight_id).await?;
        let old = row_to_flight(&existing)?;
        let capacity_changed = old.total_seats != req.total_seats;

        if capacity_changed {
            let current = self.cabin_current_tx(&mut tx, flight_id).await?;
            let (violations, adjustments) = plan_capacity_change(&current, &req.total_seats);
            if !violations.is_empty() {
                // Contract: PUT with an infeasible capacity change -> 409.
                return Err(StoreError::Conflict(violation_summary(&violations)));
            }
            self.apply_adjustments_tx(&mut tx, flight_id, &adjustments)
                .await?;
        }

        let updated: FlightRow = sqlx::query_as(&format!(
            "UPDATE flights
             SET flight_number = $2, departure_date = $3, departure_airport = $4,
                 arrival_airport = $5, departure_time = $6, arrival_time = $7,
                 aircraft_type = $8, total_seats = $9, updated_at = now()
             WHERE id = $1
             RETURNING {FLIGHT_COLUMNS}"
        ))
        .bind(flight_id)
        .bind(&req.flight_number)
        .bind(req.departure_date)
        .bind(&req.departure_airport)
        .bind(&req.arrival_airport)
        .bind(req.departure_time)
        .bind(req.arrival_time)
        .bind(&req.aircraft_type)
        .bind(Json(
            serde_json::to_value(&req.total_seats)
                .map_err(|e| StoreError::Internal(e.to_string()))?,
        ))
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(format!("flight update failed: {e}")))?;

        // FR-FLT-05: schedule changes emit `flight.schedule.changed` so the
        // notification service can run involuntary servicing (PRD §3.4.2).
        // The publisher draining the outbox lands with N8 (Q17).
        let mut changes = serde_json::Map::new();
        macro_rules! record_change {
            ($field:literal, $old:expr, $new:expr) => {
                if $old != $new {
                    changes.insert(
                        $field.to_string(),
                        serde_json::json!({
                            "old": outbox_value(&$old, $field)?,
                            "new": outbox_value(&$new, $field)?,
                        }),
                    );
                }
            };
        }
        record_change!("flight_number", old.flight_number, req.flight_number);
        record_change!("departure_date", old.departure_date, req.departure_date);
        record_change!(
            "departure_airport",
            old.departure_airport,
            req.departure_airport
        );
        record_change!("arrival_airport", old.arrival_airport, req.arrival_airport);
        record_change!("departure_time", old.departure_time, req.departure_time);
        record_change!("arrival_time", old.arrival_time, req.arrival_time);
        record_change!("aircraft_type", old.aircraft_type, req.aircraft_type);
        record_change!("total_seats", old.total_seats, req.total_seats);
        if !changes.is_empty() || capacity_changed {
            emit_outbox_tx(
                &mut tx,
                "flight",
                flight_id,
                "flight.schedule.changed",
                "schedule.changed",
                &serde_json::json!({
                    "flight_id": flight_id.to_string(),
                    "changes": changes,
                    "inventory_recalculated": capacity_changed,
                }),
            )
            .await?;
        }

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        self.regenerate_forecasts().await?;
        row_to_flight(&updated)
    }

    async fn equipment_swap(
        &self,
        flight_id: Uuid,
        req: EquipmentSwapData,
    ) -> Result<SwapOutcome, StoreError> {
        if req.aircraft_type.trim().is_empty() {
            return Err(StoreError::Invalid(
                "aircraft_type must not be empty".to_string(),
            ));
        }
        if req.total_seats.is_empty() {
            return Err(StoreError::Invalid(
                "total_seats must list at least one cabin".to_string(),
            ));
        }
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        let existing = self.lock_flight_row(&mut tx, flight_id).await?;
        let old = row_to_flight(&existing)?;

        let current = self.cabin_current_tx(&mut tx, flight_id).await?;
        let (violations, adjustments) = plan_capacity_change(&current, &req.total_seats);
        if !violations.is_empty() {
            // Contract: 422 with the violation list; transaction rolls back,
            // nothing is modified ("operator must adjust buckets/pool first").
            return Ok(SwapOutcome {
                applied: false,
                invariant_violations: violations,
                recalculated_flights: 0,
            });
        }

        self.apply_adjustments_tx(&mut tx, flight_id, &adjustments)
            .await?;
        sqlx::query(
            "UPDATE flights SET aircraft_type = $2, total_seats = $3, updated_at = now() WHERE id = $1",
        )
        .bind(flight_id)
        .bind(&req.aircraft_type)
        .bind(Json(
            serde_json::to_value(&req.total_seats)
                .map_err(|e| StoreError::Internal(e.to_string()))?,
        ))
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(format!("equipment swap update failed: {e}")))?;

        emit_outbox_tx(
            &mut tx,
            "flight",
            flight_id,
            "flight.schedule.changed",
            "schedule.changed",
            &serde_json::json!({
                "flight_id": flight_id.to_string(),
                "equipment_swap": true,
                "aircraft_type": {
                    "old": outbox_value(&old.aircraft_type, "aircraft_type")?,
                    "new": outbox_value(&req.aircraft_type, "aircraft_type")?,
                },
                "total_seats": {
                    "old": outbox_value(&old.total_seats, "total_seats")?,
                    "new": outbox_value(&req.total_seats, "total_seats")?,
                },
                "reason": outbox_value(&req.reason, "reason")?,
                "recalculated_flights": 1,
            }),
        )
        .await?;

        tx.commit()
            .await
            .map_err(|e| StoreError::Internal(e.to_string()))?;
        self.regenerate_forecasts().await?;
        Ok(SwapOutcome {
            applied: true,
            invariant_violations: Vec::new(),
            recalculated_flights: 1,
        })
    }

    /// Test utility (not exposed via any route): wipes transactional state
    /// and restores only the legacy demo seed. The deterministic fixture
    /// network (fixtures/seed-network.json) is NOT reloaded here; it is
    /// restored idempotently on the next service connect via
    /// `seed::load_fixture_network`.
    async fn reset(&self) -> Result<(), StoreError> {
        for statement in [
            "DELETE FROM od_forecasts",
            "DELETE FROM forecasts",
            "DELETE FROM seat_hold_legs",
            "DELETE FROM seat_holds",
            "DELETE FROM inventory_records",
            "DELETE FROM flights",
            "DELETE FROM guardrail_configs",
        ] {
            sqlx::query(statement)
                .execute(&self.pool)
                .await
                .map_err(|e| StoreError::Internal(e.to_string()))?;
        }
        self.seed().await?;
        // Leave forecasts matching the (demo-only) reseeded network: stale
        // od_forecasts are gone above, fixtures reload on next connect.
        self.regenerate_forecasts().await
    }
}
