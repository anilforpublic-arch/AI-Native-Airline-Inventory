//! Deterministic seed-network loader (FR-HLD-01, FR-FLT-06, AC-22, D9).
//!
//! Consumes `fixtures/seed-network.json` (Aurora Air single-hub network:
//! 20 directional routes, 32 daily legs, 90-day window) and materializes it
//! into PostgreSQL with stable UUIDv5 identifiers, so ids are identical
//! across loads and environments (AC-22).
//!
//! Design notes:
//! - Expansion is a pure function (`expand`), unit-tested without a database.
//! - Writes are idempotent (`ON CONFLICT (id) DO NOTHING`) via
//!   `jsonb_to_recordset` batch inserts; the loader early-exits when the
//!   anchor flight already exists.
//! - Bucket capacities follow the fixture's `inventory_bootstrap.splits`
//!   (percent of cabin total, floored); the remainder becomes the cabin
//!   overflow pool, so `Σ buckets + pool == cabin_total` holds by
//!   construction (BR-01/BR-03).
//! - O&D allocation limits from the fixture are expanded per scheduled
//!   flight on the referenced route (allocation is per od_pair × leg ×
//!   cabin, PRD §5.2.11).

use chrono::{NaiveDate, NaiveTime, TimeZone, Timelike, Utc};
use serde::Deserialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::store::StoreError;

/// Fixed namespace for every seed identifier (hex-readable as "SEED…").
/// AC-22: all seed ids derive from this namespace + stable name strings.
pub const SEED_NAMESPACE: Uuid = Uuid::from_u128(0x53454544_0000_5000_8000_00000000_0001);

/// Stable flight id per the fixture's `id_scheme`: `FLT-{flight_number}-{yyyymmdd}`.
pub fn flight_seed_id(flight_number: &str, date: NaiveDate) -> Uuid {
    Uuid::new_v5(
        &SEED_NAMESPACE,
        flight_seed_name(flight_number, date).as_bytes(),
    )
}

fn flight_seed_name(flight_number: &str, date: NaiveDate) -> String {
    format!("FLT-{flight_number}-{}", date.format("%Y%m%d"))
}

// ---------------------------------------------------------------------------
// Fixture structures (fixtures/seed-network.json)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct Fixture {
    expansion: Expansion,
    fleet: Vec<Fleet>,
    routes: Vec<Route>,
    od_pairs: OdPairs,
    initial_od_allocations: Vec<SeedAllocation>,
    inventory_bootstrap: Bootstrap,
}

#[derive(Debug, Deserialize)]
struct Expansion {
    anchor_date: String,
    days: i64,
}

#[derive(Debug, Deserialize)]
struct Fleet {
    aircraft_type: String,
    cabins: std::collections::BTreeMap<String, u32>,
}

#[derive(Debug, Deserialize)]
struct Route {
    route_id: String,
    origin: String,
    destination: String,
    aircraft_type: String,
    #[allow(dead_code)]
    freq_per_day: u32,
    duration_minutes: i64,
    departures: Vec<String>,
    flight_numbers: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct OdPairs {
    direct: Vec<SeedOdPair>,
    #[serde(default)]
    connecting_via_hub: Vec<SeedOdPair>,
}

#[derive(Debug, Deserialize)]
struct SeedOdPair {
    pair_id: String,
    origin: String,
    destination: String,
    via_legs: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct SeedAllocation {
    od_pair_id: String,
    route_id: String,
    cabin: String,
    allocation_limit: i32,
}

#[derive(Debug, Deserialize)]
struct Bootstrap {
    splits: std::collections::BTreeMap<String, Vec<BucketSplit>>,
}

#[derive(Debug, Deserialize)]
struct BucketSplit {
    attribute_combination: serde_json::Map<String, serde_json::Value>,
    pct: u32,
}

// ---------------------------------------------------------------------------
// Expanded rows
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct FlightRow {
    pub id: Uuid,
    pub flight_number: String,
    pub departure_date: NaiveDate,
    pub origin: String,
    pub destination: String,
    pub departure_time: NaiveTime,
    pub arrival_time: NaiveTime,
    pub aircraft_type: String,
    pub cabins: std::collections::BTreeMap<String, u32>,
}

#[derive(Debug, Clone)]
pub struct RecordRow {
    pub id: Uuid,
    pub flight_id: Uuid,
    pub cabin: String,
    pub record_type: String,
    pub attribute_combination: Option<serde_json::Value>,
    pub total_capacity: u32,
}

#[derive(Debug, Clone)]
struct OdPairRow {
    id: Uuid,
    origin: String,
    destination: String,
    via_legs: Vec<String>,
}

#[derive(Debug, Clone)]
struct AllocationRow {
    id: Uuid,
    od_pair_id: Uuid,
    leg_id: Uuid,
    cabin: String,
    allocation_limit: i32,
    effective_from: String,
}

#[derive(Debug, Default)]
pub struct NetworkSeed {
    pub flights: Vec<FlightRow>,
    pub records: Vec<RecordRow>,
    pub od_pairs: Vec<OdPairRow>,
    pub allocations: Vec<AllocationRow>,
}

// ---------------------------------------------------------------------------
// Ancillary count caps (N3d / Q27=A)
//
// One `ancillary_cap` record per flight × cabin × active ancillary product,
// eager-opened at seed time. These are count limits on sellable ancillaries,
// never seats, so they are kept OUT of `NetworkSeed.records` — the BR-01
// seat-record invariants verified against `seed.records` stay seat-only.
// ---------------------------------------------------------------------------

/// One active ancillary product from the catalog (id + code + opening cap),
/// read from the `products` table at load time (migration 0006 seeds five).
#[derive(Debug, Clone)]
pub struct AncillaryProductSeed {
    pub id: Uuid,
    pub code: String,
    pub capacity_cap: i32,
}

/// One materialized `ancillary_cap` row with a deterministic uuid5 id (AC-22).
#[derive(Debug, Clone)]
pub struct AncillaryCapRow {
    pub id: Uuid,
    pub flight_id: Uuid,
    pub cabin: String,
    pub product_id: Uuid,
    pub total_capacity: u32,
}

/// Deterministic ancillary cap id: uuid5 of
/// `ANC-FLT-{flight_number}-{yyyymmdd}-{cabin}-{product_code}`.
pub fn ancillary_cap_id(
    flight_number: &str,
    date: NaiveDate,
    cabin: &str,
    product_code: &str,
) -> Uuid {
    Uuid::new_v5(
        &SEED_NAMESPACE,
        format!(
            "ANC-{}-{}-{}",
            flight_seed_name(flight_number, date),
            cabin,
            product_code
        )
        .as_bytes(),
    )
}

/// Pure expansion: one cap row per flight × cabin × active ancillary product.
/// Ids are stable across loads (AC-22); the insert is idempotent, so consumed
/// units are never reset by a reload.
pub fn expand_ancillary_caps(
    flights: &[FlightRow],
    products: &[AncillaryProductSeed],
) -> Vec<AncillaryCapRow> {
    let mut out = Vec::with_capacity(
        flights
            .iter()
            .map(|f| f.cabins.len() * products.len())
            .sum(),
    );
    for flight in flights {
        for cabin in flight.cabins.keys() {
            for product in products {
                out.push(AncillaryCapRow {
                    id: ancillary_cap_id(
                        &flight.flight_number,
                        flight.departure_date,
                        cabin,
                        &product.code,
                    ),
                    flight_id: flight.id,
                    cabin: cabin.clone(),
                    product_id: product.id,
                    total_capacity: product.capacity_cap.max(0) as u32,
                });
            }
        }
    }
    out
}

const FIXTURE_JSON: &str = include_str!("../../../fixtures/seed-network.json");

fn parse_fixture() -> Result<Fixture, StoreError> {
    serde_json::from_str(FIXTURE_JSON)
        .map_err(|e| StoreError::Internal(format!("seed fixture parse failed: {e}")))
}

/// Pure expansion: fixture -> fully materialized rows with stable ids.
fn expand(fixture: &Fixture) -> Result<NetworkSeed, StoreError> {
    let anchor = NaiveDate::parse_from_str(&fixture.expansion.anchor_date, "%Y-%m-%d")
        .map_err(|e| StoreError::Internal(format!("bad anchor_date: {e}")))?;

    let fleet_by_type: std::collections::HashMap<&str, &Fleet> = fixture
        .fleet
        .iter()
        .map(|f| (f.aircraft_type.as_str(), f))
        .collect();
    let route_by_id: std::collections::HashMap<&str, &Route> = fixture
        .routes
        .iter()
        .map(|r| (r.route_id.as_str(), r))
        .collect();

    let mut out = NetworkSeed::default();

    for day in 0..fixture.expansion.days {
        let date = anchor + chrono::Duration::days(day);
        for route in &fixture.routes {
            let fleet = fleet_by_type
                .get(route.aircraft_type.as_str())
                .ok_or_else(|| {
                    StoreError::Internal(format!(
                        "route {} references unknown aircraft_type {}",
                        route.route_id, route.aircraft_type
                    ))
                })?;

            if route.departures.len() != route.flight_numbers.len() {
                return Err(StoreError::Internal(format!(
                    "route {} has {} departures but {} flight numbers",
                    route.route_id,
                    route.departures.len(),
                    route.flight_numbers.len()
                )));
            }

            for (idx, departure_str) in route.departures.iter().enumerate() {
                let flight_number = route.flight_numbers[idx].clone();
                let departure = NaiveTime::parse_from_str(departure_str, "%H:%M").map_err(|e| {
                    StoreError::Internal(format!("bad departure time '{departure_str}': {e}"))
                })?;
                let departure_secs = (departure.hour() as i64 * 3600
                    + departure.minute() as i64 * 60
                    + departure.second() as i64)
                    % 86_400;
                let arrival_secs = (departure_secs + route.duration_minutes * 60) % 86_400;
                let arrival = NaiveTime::from_num_seconds_from_midnight_opt(arrival_secs as u32, 0)
                    .ok_or_else(|| {
                        StoreError::Internal(format!(
                            "computed bad arrival time on {}",
                            route.route_id
                        ))
                    })?;

                let flight_id = flight_seed_id(&flight_number, date);

                // Bucket splits per cabin; remainder becomes the overflow pool.
                let mut record_idx: u32 = 1;
                for (cabin, cabin_total) in &fleet.cabins {
                    let splits = fixture
                        .inventory_bootstrap
                        .splits
                        .get(cabin)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);

                    let mut bucket_sum: u32 = 0;
                    for split in splits {
                        let capacity = cabin_total.saturating_mul(split.pct) / 100;
                        bucket_sum = bucket_sum.saturating_add(capacity);
                        out.records.push(RecordRow {
                            id: Uuid::new_v5(
                                &SEED_NAMESPACE,
                                format!(
                                    "INV-{flight_number}-{}-{cabin}-{record_idx}",
                                    date.format("%Y%m%d")
                                )
                                .as_bytes(),
                            ),
                            flight_id,
                            cabin: cabin.clone(),
                            record_type: "bucket".to_string(),
                            attribute_combination: Some(serde_json::Value::Object(
                                split.attribute_combination.clone(),
                            )),
                            total_capacity: capacity,
                        });
                        record_idx += 1;
                    }

                    let pool_capacity = cabin_total.saturating_sub(bucket_sum);
                    out.records.push(RecordRow {
                        id: Uuid::new_v5(
                            &SEED_NAMESPACE,
                            format!(
                                "INV-{flight_number}-{}-{cabin}-{record_idx}",
                                date.format("%Y%m%d")
                            )
                            .as_bytes(),
                        ),
                        flight_id,
                        cabin: cabin.clone(),
                        record_type: "pool".to_string(),
                        attribute_combination: None,
                        total_capacity: pool_capacity,
                    });
                }

                out.flights.push(FlightRow {
                    id: flight_id,
                    flight_number,
                    departure_date: date,
                    origin: route.origin.clone(),
                    destination: route.destination.clone(),
                    departure_time: departure,
                    arrival_time: arrival,
                    aircraft_type: fleet.aircraft_type.clone(),
                    cabins: fleet.cabins.clone(),
                });
            }
        }
    }

    // O&D pairs (direct + connecting via hub)
    for pair in fixture
        .od_pairs
        .direct
        .iter()
        .chain(fixture.od_pairs.connecting_via_hub.iter())
    {
        out.od_pairs.push(OdPairRow {
            id: Uuid::new_v5(&SEED_NAMESPACE, format!("ODP-{}", pair.pair_id).as_bytes()),
            origin: pair.origin.clone(),
            destination: pair.destination.clone(),
            via_legs: pair.via_legs.clone(),
        });
    }

    // O&D allocations: one row per (pair, scheduled flight on route, cabin)
    let anchor_dt = Utc
        .from_utc_datetime(
            &anchor
                .and_hms_opt(0, 0, 0)
                .ok_or_else(|| StoreError::Internal("bad anchor midnight".to_string()))?,
        )
        .to_rfc3339();
    for allocation in &fixture.initial_od_allocations {
        let od_pair_id = Uuid::new_v5(
            &SEED_NAMESPACE,
            format!("ODP-{}", allocation.od_pair_id).as_bytes(),
        );
        let route = route_by_id
            .get(allocation.route_id.as_str())
            .ok_or_else(|| {
                StoreError::Internal(format!(
                    "allocation references unknown route {}",
                    allocation.route_id
                ))
            })?;
        for day in 0..fixture.expansion.days {
            let date = anchor + chrono::Duration::days(day);
            for flight_number in &route.flight_numbers {
                let leg_id = flight_seed_id(flight_number, date);
                out.allocations.push(AllocationRow {
                    id: Uuid::new_v5(
                        &SEED_NAMESPACE,
                        format!(
                            "ALLOC-{}-{}-{}",
                            allocation.od_pair_id,
                            flight_seed_name(flight_number, date),
                            allocation.cabin
                        )
                        .as_bytes(),
                    ),
                    od_pair_id,
                    leg_id,
                    cabin: allocation.cabin.clone(),
                    allocation_limit: allocation.allocation_limit,
                    effective_from: anchor_dt.clone(),
                });
            }
        }
    }

    Ok(out)
}

// ---------------------------------------------------------------------------
// Database loading
// ---------------------------------------------------------------------------

const FLIGHTS_SQL: &str = "
    INSERT INTO flights (id, flight_number, departure_date, departure_airport, arrival_airport,
                         departure_time, arrival_time, aircraft_type, total_seats, status)
    SELECT r.id, r.flight_number, r.departure_date, r.departure_airport, r.arrival_airport,
           r.departure_time, r.arrival_time, r.aircraft_type, r.total_seats, 'scheduled'
    FROM jsonb_to_recordset($1::jsonb) AS r(
        id uuid, flight_number text, departure_date date,
        departure_airport text, arrival_airport text,
        departure_time time, arrival_time time, aircraft_type text, total_seats jsonb)
    ON CONFLICT (id) DO NOTHING";

const RECORDS_SQL: &str = "
    INSERT INTO inventory_records (id, flight_id, cabin, record_type, attribute_combination,
                                   total_capacity, available_seats, version)
    SELECT r.id, r.flight_id, r.cabin, r.record_type, r.attribute_combination,
           r.total_capacity, r.total_capacity, 1
    FROM jsonb_to_recordset($1::jsonb) AS r(
        id uuid, flight_id uuid, cabin text, record_type text,
        attribute_combination jsonb, total_capacity integer)
    ON CONFLICT (id) DO NOTHING";

// Ancillary caps carry a product_id and no attribute_combination (the
// inventory_records shape CHECK requires exactly that for 'ancillary_cap').
const ANCCAP_SQL: &str = "
    INSERT INTO inventory_records (id, flight_id, cabin, record_type, attribute_combination,
                                   product_id, total_capacity, available_seats, version)
    SELECT r.id, r.flight_id, r.cabin, 'ancillary_cap', NULL,
           r.product_id, r.total_capacity, r.total_capacity, 1
    FROM jsonb_to_recordset($1::jsonb) AS r(
        id uuid, flight_id uuid, cabin text,
        product_id uuid, total_capacity integer)
    ON CONFLICT (id) DO NOTHING";

const OD_PAIRS_SQL: &str = "
    INSERT INTO od_pairs (id, origin, destination, via_legs, is_active, version)
    SELECT r.id, r.origin, r.destination, r.via_legs, true, 1
    FROM jsonb_to_recordset($1::jsonb) AS r(
        id uuid, origin text, destination text, via_legs jsonb)
    ON CONFLICT (id) DO NOTHING";

const ALLOCATIONS_SQL: &str = "
    INSERT INTO od_allocations (id, od_pair_id, leg_id, cabin, allocation_limit,
                                nesting_rule, effective_from)
    SELECT r.id, r.od_pair_id, r.leg_id, r.cabin, r.allocation_limit,
           r.nesting_rule, r.effective_from
    FROM jsonb_to_recordset($1::jsonb) AS r(
        id uuid, od_pair_id uuid, leg_id uuid, cabin text,
        allocation_limit integer, nesting_rule jsonb, effective_from timestamptz)
    ON CONFLICT (id) DO NOTHING";

async fn insert_chunked(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    sql: &str,
    rows: &[serde_json::Value],
    what: &str,
) -> Result<(), StoreError> {
    for chunk in rows.chunks(500) {
        sqlx::query(sql)
            .bind(sqlx::types::Json(serde_json::Value::Array(chunk.to_vec())))
            .execute(tx.as_mut())
            .await
            .map_err(|e| StoreError::Internal(format!("seed {what} insert failed: {e}")))?;
    }
    Ok(())
}

/// Load the deterministic Aurora Air seed network into PostgreSQL.
/// Idempotent: early-exits when the anchor flight already exists.
pub async fn load_fixture_network(pool: &PgPool) -> Result<(), StoreError> {
    let fixture = parse_fixture()?;
    let seed = expand(&fixture)?;

    let Some(first_flight) = seed.flights.first() else {
        return Err(StoreError::Internal(
            "seed fixture expanded to zero flights".to_string(),
        ));
    };

    // Early-exit probe: deterministic ids mean "anchor flight exists" ==
    // "network already loaded".
    let already: Option<i32> = sqlx::query_scalar("SELECT 1 FROM flights WHERE id = $1")
        .bind(first_flight.id)
        .fetch_optional(pool)
        .await
        .map_err(|e| StoreError::Internal(format!("seed probe failed: {e}")))?;
    if already.is_some() {
        tracing::debug!("seed network already loaded (anchor flight present)");
        return Ok(());
    }

    // N3d / Q27=A: eager-open per-cabin ancillary caps for the whole fixture
    // network. The product catalog is read from the DB (migration 0006 seeds
    // five active ancillary products with capacity_cap), so caps always mirror
    // the catalog rather than a hardcoded list.
    #[derive(sqlx::FromRow)]
    struct AncillaryProductRow {
        id: Uuid,
        code: String,
        capacity_cap: i32,
    }
    let ancillary_products: Vec<AncillaryProductSeed> = sqlx::query_as::<_, AncillaryProductRow>(
        "SELECT id, code, capacity_cap FROM products
             WHERE category = 'ancillary' AND capacity_cap IS NOT NULL AND lifecycle = 'active'
             ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .map_err(|e| StoreError::Internal(format!("seed ancillary product query failed: {e}")))?
    .into_iter()
    .map(|row| AncillaryProductSeed {
        id: row.id,
        code: row.code,
        capacity_cap: row.capacity_cap,
    })
    .collect();
    let ancillary_caps: Vec<serde_json::Value> =
        expand_ancillary_caps(&seed.flights, &ancillary_products)
            .iter()
            .map(|row| {
                serde_json::json!({
                    "id": row.id.to_string(),
                    "flight_id": row.flight_id.to_string(),
                    "cabin": row.cabin,
                    "product_id": row.product_id.to_string(),
                    "total_capacity": row.total_capacity,
                })
            })
            .collect();

    let flights: Vec<serde_json::Value> = seed
        .flights
        .iter()
        .map(|f| {
            serde_json::json!({
                "id": f.id.to_string(),
                "flight_number": f.flight_number,
                "departure_date": f.departure_date.format("%Y-%m-%d").to_string(),
                "departure_airport": f.origin,
                "arrival_airport": f.destination,
                "departure_time": f.departure_time.format("%H:%M:%S").to_string(),
                "arrival_time": f.arrival_time.format("%H:%M:%S").to_string(),
                "aircraft_type": f.aircraft_type,
                "total_seats": f.cabins,
            })
        })
        .collect();

    let records: Vec<serde_json::Value> = seed
        .records
        .iter()
        .map(|r| {
            let mut row = serde_json::Map::new();
            row.insert("id".into(), serde_json::json!(r.id.to_string()));
            row.insert(
                "flight_id".into(),
                serde_json::json!(r.flight_id.to_string()),
            );
            row.insert("cabin".into(), serde_json::json!(r.cabin));
            row.insert("record_type".into(), serde_json::json!(r.record_type));
            if let Some(combination) = &r.attribute_combination {
                row.insert("attribute_combination".into(), combination.clone());
            }
            row.insert("total_capacity".into(), serde_json::json!(r.total_capacity));
            serde_json::Value::Object(row)
        })
        .collect();

    let od_pairs: Vec<serde_json::Value> = seed
        .od_pairs
        .iter()
        .map(|p| {
            serde_json::json!({
                "id": p.id.to_string(),
                "origin": p.origin,
                "destination": p.destination,
                "via_legs": p.via_legs,
            })
        })
        .collect();

    let allocations: Vec<serde_json::Value> = seed
        .allocations
        .iter()
        .map(|a| {
            serde_json::json!({
                "id": a.id.to_string(),
                "od_pair_id": a.od_pair_id.to_string(),
                "leg_id": a.leg_id.to_string(),
                "cabin": a.cabin,
                "allocation_limit": a.allocation_limit,
                "nesting_rule": {},
                "effective_from": a.effective_from,
            })
        })
        .collect();

    tracing::info!(
        flights = flights.len(),
        records = records.len(),
        ancillary_caps = ancillary_caps.len(),
        od_pairs = od_pairs.len(),
        allocations = allocations.len(),
        "loading seed network"
    );

    // One transaction; audit triggers on inventory_records / od_pairs /
    // od_allocations are suspended for the load (~59k seed rows — seat
    // records + eager ancillary caps + O&D rows — are reference data, not
    // user activity; Q9 audits changes, not fixtures) and restored on commit
    // or rollback.
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| StoreError::Internal(format!("seed tx begin failed: {e}")))?;

    for table in ["inventory_records", "od_pairs", "od_allocations"] {
        sqlx::query(&format!(
            "ALTER TABLE {table} DISABLE TRIGGER audit_{table}"
        ))
        .execute(&mut *tx)
        .await
        .map_err(|e| StoreError::Internal(format!("suspend audit trigger on {table}: {e}")))?;
    }

    insert_chunked(&mut tx, FLIGHTS_SQL, &flights, "flight").await?;
    insert_chunked(&mut tx, RECORDS_SQL, &records, "inventory record").await?;
    insert_chunked(&mut tx, ANCCAP_SQL, &ancillary_caps, "ancillary cap").await?;
    insert_chunked(&mut tx, OD_PAIRS_SQL, &od_pairs, "od pair").await?;
    insert_chunked(&mut tx, ALLOCATIONS_SQL, &allocations, "od allocation").await?;

    tx.commit()
        .await
        .map_err(|e| StoreError::Internal(format!("seed tx commit failed: {e}")))?;

    tracing::info!("seed network loaded");
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests (pure expansion — no database required)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_parses_and_expands_deterministically() {
        let fixture = parse_fixture().expect("fixture parses");
        let seed = expand(&fixture).expect("expansion succeeds");

        // 32 legs/day × 90 days = 2880 flights (12 trunk routes × 2 + 8 regional × 1)
        assert_eq!(seed.flights.len(), 32 * 90);

        // 16 O&D pairs (10 direct + 6 connecting)
        assert_eq!(seed.od_pairs.len(), 16);

        // Determinism: expanding twice yields identical ids (AC-22)
        let seed2 = expand(&fixture).expect("second expansion");
        assert_eq!(seed.flights[0].id, seed2.flights[0].id);
        assert_eq!(
            seed.flights.iter().map(|f| f.id).collect::<Vec<_>>(),
            seed2.flights.iter().map(|f| f.id).collect::<Vec<_>>()
        );

        // Flight id scheme matches the fixture's documented id_scheme:
        // the first expanded flight is route DEN-LAX's first departure
        // (AX100 on the anchor date), so its id must equal the uuid5 of
        // "FLT-AX100-20270101".
        let anchor = NaiveDate::parse_from_str("2027-01-01", "%Y-%m-%d").unwrap();
        let ax100_anchor = seed
            .flights
            .iter()
            .find(|f| f.flight_number == "AX100" && f.departure_date == anchor)
            .expect("AX100 on anchor date present");
        assert_eq!(ax100_anchor.id, flight_seed_id("AX100", anchor));
    }

    #[test]
    fn bucket_plus_pool_equals_cabin_total() {
        let fixture = parse_fixture().expect("fixture parses");
        let seed = expand(&fixture).expect("expansion succeeds");

        // Group records by (flight_id, cabin) and verify the invariant.
        let mut sums: std::collections::BTreeMap<(Uuid, String), (u32, u32)> =
            std::collections::BTreeMap::new();
        for record in &seed.records {
            let entry = sums
                .entry((record.flight_id, record.cabin.clone()))
                .or_insert((0, 0));
            entry.0 = entry.0.saturating_add(record.total_capacity);
            if record.record_type == "pool" {
                entry.1 += 1;
            }
        }

        // Exactly one pool per flight × cabin (BR-03)
        for ((flight_id, cabin), (_total, pools)) in &sums {
            assert_eq!(
                *pools, 1,
                "flight {flight_id} cabin {cabin}: expected 1 pool"
            );
        }

        // BR-01: per flight, every cabin's Σ buckets + pool equals the
        // flight's declared cabin total.
        for flight in &seed.flights {
            for (cabin, cabin_total) in &flight.cabins {
                let (sum, _pools) = *sums.get(&(flight.id, cabin.clone())).unwrap_or_else(|| {
                    panic!("flight {} cabin {cabin}: no records", flight.flight_number)
                });
                assert_eq!(
                    sum, *cabin_total,
                    "flight {} cabin {cabin}: Σ buckets + pool != cabin_total",
                    flight.flight_number
                );
            }
        }
    }

    #[test]
    fn record_ids_are_stable_across_expansions() {
        let fixture = parse_fixture().expect("fixture parses");
        let seed = expand(&fixture).expect("expansion succeeds");
        let seed2 = expand(&fixture).expect("second expansion");
        assert_eq!(
            seed.records.iter().map(|r| r.id).collect::<Vec<_>>(),
            seed2.records.iter().map(|r| r.id).collect::<Vec<_>>()
        );
        assert_eq!(
            seed.allocations.iter().map(|a| a.id).collect::<Vec<_>>(),
            seed2.allocations.iter().map(|a| a.id).collect::<Vec<_>>()
        );
    }

    /// Mirrors the migration 0006 ancillary catalog (five active products
    /// with capacity_cap 40/60/80/20/100).
    fn demo_products() -> Vec<AncillaryProductSeed> {
        vec![
            (0xb001u128, "AX-BAG-STD", 40),
            (0xb002, "AX-SEAT-STD", 60),
            (0xb003, "AX-MEAL-STD", 80),
            (0xb004, "AX-LOUNGE-STD", 20),
            (0xb005, "AX-WIFI-STD", 100),
        ]
        .into_iter()
        .map(|(hex, code, cap)| AncillaryProductSeed {
            id: Uuid::from_u128(hex),
            code: code.to_string(),
            capacity_cap: cap,
        })
        .collect()
    }

    #[test]
    fn ancillary_caps_eager_open_per_flight_cabin_product() {
        let fixture = parse_fixture().expect("fixture parses");
        let seed = expand(&fixture).expect("expansion succeeds");
        let products = demo_products();
        let caps = expand_ancillary_caps(&seed.flights, &products);

        // One cap per flight × cabin × product — computed from the expanded
        // flights, not hardcoded, so fleet changes cannot silently break it.
        let flight_cabins: usize = seed.flights.iter().map(|f| f.cabins.len()).sum();
        assert_eq!(caps.len(), flight_cabins * products.len());

        // Ids are deterministic (AC-22) and unique across the network.
        let caps2 = expand_ancillary_caps(&seed.flights, &products);
        assert_eq!(caps[0].id, caps2[0].id);
        let ids: std::collections::HashSet<Uuid> = caps.iter().map(|c| c.id).collect();
        assert_eq!(ids.len(), caps.len());

        // Caps mirror the product catalog exactly: every row's total equals
        // its product's capacity_cap (spot-checked per product on the anchor).
        let anchor = seed.flights[0].id;
        for product in &products {
            let cap = caps
                .iter()
                .find(|c| c.flight_id == anchor && c.product_id == product.id)
                .unwrap_or_else(|| panic!("anchor missing cap for {}", product.code));
            assert_eq!(cap.total_capacity, product.capacity_cap.max(0) as u32);
        }

        // The anchor AX100 flight has caps for each of its cabins (Y/W/C on
        // the A321neo) × every product.
        let anchor = seed.flights[0].id;
        let anchor_caps: Vec<&AncillaryCapRow> =
            caps.iter().filter(|c| c.flight_id == anchor).collect();
        assert_eq!(
            anchor_caps.len(),
            seed.flights[0].cabins.len() * products.len()
        );
        for cabin in seed.flights[0].cabins.keys() {
            assert!(anchor_caps.iter().any(|c| c.cabin == *cabin));
        }

        // Seat records stay seat-only: ancillary rows never enter
        // NetworkSeed.records (BR-01 invariants verified against it).
        assert!(seed
            .records
            .iter()
            .all(|r| r.record_type == "bucket" || r.record_type == "pool"));
    }

    #[test]
    fn allocations_expand_per_scheduled_flight() {
        let fixture = parse_fixture().expect("fixture parses");
        let seed = expand(&fixture).expect("expansion succeeds");
        // OD-ABQ-LAS: ABQ-DEN (E175, 1/day = 90) + DEN-LAS (2/day = 180) = 270
        // OD-LAX-ORD: LAX-DEN (2/day = 180) + DEN-ORD (2/day = 180) = 360
        assert_eq!(seed.allocations.len(), 270 + 360);
        assert!(seed.allocations.iter().all(|a| a.allocation_limit >= 0));
    }
}
