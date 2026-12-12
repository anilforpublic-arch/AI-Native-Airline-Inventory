use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

use inventory_core::{
    AttributeCombination, HoldStatus, InventoryError, RecordSeed, RecordType, WorldState,
};

use crate::flights::{
    apply_adjustments, cabin_current_of, open_seed_map, plan_capacity_change,
    validate_flight_create, EquipmentSwapData, FlightCreateData, FlightData, FlightListQuery,
    FlightPage, SwapOutcome,
};

pub const DEMO_FLIGHT_ID: Uuid = Uuid::from_u128(0x4000_8000_0000_0000_0000_0000_0000_0101);
pub const DEMO_FLIGHT_ID_RETURN: Uuid = Uuid::from_u128(0x4000_8000_0000_0000_0000_0000_0000_0102);
pub const DEMO_GUARDRAIL_ID: Uuid = Uuid::from_u128(0x4000_8000_0000_0000_0000_0000_0000_ca01);
pub const DEMO_OD_PAIR_ID: Uuid = Uuid::from_u128(0x4000_8000_0000_0000_0000_0000_0000_0d01);
pub const DEMO_ALLOCATION_ID: Uuid = Uuid::from_u128(0x4000_8000_0000_0000_0000_0000_0000_0d02);

pub fn seed_record_id(flight: u16, cabin: u8, record: u8) -> Uuid {
    Uuid::from_u128(
        0x4000_8000_0000_0000_0000_0000_0000_0000
            | ((flight as u128) << 48)
            | ((cabin as u128) << 40)
            | ((record as u128) << 32),
    )
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("unknown flight {0}")]
    FlightNotFound(Uuid),
    #[error("unknown cabin '{cabin}' for flight {flight_id}")]
    CabinNotFound { cabin: String, flight_id: Uuid },
    #[error("unknown hold {0}")]
    HoldNotFound(Uuid),
    #[error("unknown OD allocation {0}")]
    AllocationNotFound(Uuid),
    #[error("unknown OD pair {0}")]
    OdPairNotFound(Uuid),
    #[error(
        "insufficient availability in cabin {cabin}: requested {requested}, sellable {available}"
    )]
    InsufficientAvailability {
        cabin: String,
        requested: u32,
        available: u32,
    },
    #[error("hold {id} is not active (status: {status})")]
    HoldNotActive { id: Uuid, status: String },
    /// Feasible-state conflict (e.g. a schedule/capacity edit that would
    /// break the BR-01 invariant). Mapped to HTTP 409 by the handlers.
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("invalid request: {0}")]
    Invalid(String),
    #[error("storage error: {0}")]
    Internal(String),
}

impl StoreError {
    pub fn from_inventory(err: InventoryError) -> Self {
        match err {
            InventoryError::InsufficientAvailability {
                cabin,
                requested,
                available,
            } => StoreError::InsufficientAvailability {
                cabin,
                requested,
                available,
            },
            InventoryError::UnknownCabin(cabin, flight_id) => StoreError::CabinNotFound {
                cabin,
                flight_id: flight_id.parse().unwrap_or(Uuid::nil()),
            },
            InventoryError::HoldNotActive { id, status } => StoreError::HoldNotActive {
                id: id.parse().unwrap_or(Uuid::nil()),
                status,
            },
            // Unknown hold -> 404 hold_not_found (handlers), not a 500.
            InventoryError::HoldNotFound(id) => {
                StoreError::HoldNotFound(id.parse().unwrap_or(Uuid::nil()))
            }
            other => StoreError::Internal(other.to_string()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RecordData {
    pub cabin: String,
    pub id: Uuid,
    pub record_type: RecordType,
    /// Typed attribute values (N3b): booleans stay booleans, enums stay
    /// strings — never stringified.
    pub combination: Option<BTreeMap<String, serde_json::Value>>,
    pub total_capacity: u32,
    pub available_seats: u32,
    pub hold_seats: u32,
    pub blocked_seats: u32,
    pub confirmed_seats: u32,
    pub version: u64,
}

#[derive(Debug, Clone)]
pub struct AvailabilityLegSpec {
    pub flight_id: Uuid,
    pub cabin: Option<String>,
    pub od_pair_id: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct AvailabilityLegRecord {
    pub flight_id: Uuid,
    pub records: Vec<RecordData>,
    pub od_constrained_available: Option<u32>,
}

/// O&D allocation row (migration 0003 `od_allocations`): one pair × leg ×
/// cabin limit. `nesting_rule` is stored/returned verbatim — its semantics
/// are not interpreted in this slice.
#[derive(Debug, Clone, PartialEq)]
pub struct OdAllocationData {
    pub id: Uuid,
    pub od_pair_id: Uuid,
    pub leg_id: Uuid,
    pub cabin: String,
    pub allocation_limit: u32,
    pub nesting_rule: serde_json::Value,
    pub effective_from: DateTime<Utc>,
    pub effective_to: Option<DateTime<Utc>>,
    pub updated_by: Option<Uuid>,
    pub version: u64,
}

/// Create payload after handler-side parsing (dates already parsed).
#[derive(Debug, Clone)]
pub struct OdAllocationCreateData {
    pub od_pair_id: Uuid,
    pub leg_id: Uuid,
    pub cabin: String,
    pub allocation_limit: i64,
    pub nesting_rule: Option<serde_json::Value>,
    pub effective_from: Option<DateTime<Utc>>,
    pub effective_to: Option<DateTime<Utc>>,
}

/// Update payload: `None` = retain stored value for most fields.
/// `effective_to` needs presence tracking — `Some(None)` clears the window
/// end, `None` retains it entirely.
#[derive(Debug, Clone)]
pub struct OdAllocationUpdateData {
    pub od_pair_id: Option<Uuid>,
    pub leg_id: Option<Uuid>,
    pub cabin: Option<String>,
    pub allocation_limit: Option<i64>,
    pub nesting_rule: Option<serde_json::Value>,
    pub effective_from: Option<DateTime<Utc>>,
    pub effective_to: Option<Option<DateTime<Utc>>>,
    pub expected_version: u64,
}

#[derive(Debug, Clone, Default)]
pub struct OdAllocationListQuery {
    pub od_pair_id: Option<Uuid>,
    pub cursor: Option<String>,
    pub limit: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct OdAllocationPage {
    pub items: Vec<OdAllocationData>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AvailabilityResult {
    pub legs: Vec<AvailabilityLegRecord>,
    pub itinerary_available: u32,
}

#[derive(Debug, Clone)]
pub struct HoldLegSpec {
    pub flight_id: Uuid,
    pub cabin: String,
    /// Typed attribute values for hierarchical matching (N3b / Q26=A).
    pub attributes: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone)]
pub struct HoldRequest {
    pub legs: Vec<HoldLegSpec>,
    pub seats: u32,
    pub ttl_minutes: i64,
    pub offer_id: Option<Uuid>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HoldLegRecord {
    pub flight_id: Uuid,
    pub cabin: String,
    pub record_id: Uuid,
    pub seats: u32,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HoldRecord {
    pub id: Uuid,
    pub legs: Vec<HoldLegRecord>,
    pub seats: u32,
    pub status: HoldStatus,
    pub expires_at: DateTime<Utc>,
    pub created_by_order: Option<Uuid>,
}

/// A per-cabin ancillary count cap (Q27=A / DD-02). One record per
/// (flight, cabin, ancillary product). Never part of the seat ledger — these
/// are count limits on sellable ancillaries, not seats.
#[derive(Debug, Clone)]
pub struct AncillaryCapData {
    pub flight_id: Uuid,
    pub cabin: String,
    pub product_id: Uuid,
    pub product_code: String,
    pub total_capacity: u32,
    /// total − blocked − held − sold (sellable ancillary units).
    pub available_units: u32,
    pub held_units: u32,
    pub sold_units: u32,
    pub blocked_units: u32,
    pub version: u64,
}

/// Consume/restore request for an ancillary cap.
#[derive(Debug, Clone)]
pub struct AncillaryConsumeRequest {
    pub flight_id: Uuid,
    pub cabin: String,
    pub product_id: Uuid,
    pub units: u32,
}

/// Demo ancillary catalog mirroring migration 0006 reference data (products
/// `…b001..b005`). MemoryStore has no products table, so this is the single
/// source of caps for the in-memory backend; PostgresStore reads the real
/// products table. IDs/codes/caps MUST match 0006 so conformance tests behave
/// identically across backends.
pub fn demo_ancillary_products() -> Vec<(Uuid, &'static str, u32)> {
    vec![
        (
            Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_b001),
            "AX-BAG-STD",
            40,
        ),
        (
            Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_b002),
            "AX-SEAT-STD",
            60,
        ),
        (
            Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_b003),
            "AX-MEAL-STD",
            80,
        ),
        (
            Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_b004),
            "AX-LOUNGE-STD",
            20,
        ),
        (
            Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_b005),
            "AX-WIFI-STD",
            100,
        ),
    ]
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GuardrailRecord {
    pub id: Option<Uuid>,
    pub scope_type: String,
    pub scope_ref: Option<Uuid>,
    pub capacity_cap_pct: u32,
    pub rate_limit_minutes: u32,
    pub lock_state: String,
    pub locked_by: Option<Uuid>,
    pub circuit_breaker_threshold: serde_json::Value,
}

#[async_trait]
pub trait InventoryStore: Send + Sync {
    async fn availability(
        &self,
        itinerary: &[AvailabilityLegSpec],
    ) -> Result<AvailabilityResult, StoreError>;
    async fn create_hold(&self, req: HoldRequest) -> Result<HoldRecord, StoreError>;
    async fn get_hold(&self, hold_id: Uuid) -> Result<Option<HoldRecord>, StoreError>;
    async fn list_holds(&self, status: Option<&str>) -> Result<Vec<HoldRecord>, StoreError>;
    /// Convert an active hold into confirmed seats (FR-HLD-07 / AC-07). The
    /// two-step hold→confirm flow: the seat allocation made at hold time is
    /// promoted from `holds` to `confirmed`. Errors `HoldNotActive` (409) if
    /// the hold is not currently active (expired, released, or already
    /// confirmed). `order_id` is linked for traceability (N7 passes the order
    /// that confirms the hold); it does not change the seat math.
    async fn confirm_hold(
        &self,
        hold_id: Uuid,
        order_id: Option<Uuid>,
    ) -> Result<HoldRecord, StoreError>;
    /// Release an active hold back to sellable inventory (FR-HLD-07 / EC-03).
    /// Errors `HoldNotActive` (409) if the hold is not currently active.
    async fn release_hold(&self, hold_id: Uuid) -> Result<HoldRecord, StoreError>;

    // -- N3d: ancillary count-based caps (DD-02; FR-PRT-03/FR-INV-12) -------

    /// All ancillary capacity records for a flight (per cabin × ancillary
    /// product), with remaining availability. Seat ledgers are untouched —
    /// ancillary caps never enter `WorldState` (BR-01 sums stay seat-only).
    async fn list_ancillary_caps(
        &self,
        flight_id: Uuid,
    ) -> Result<Vec<AncillaryCapData>, StoreError>;
    /// Consume `units` of an ancillary product's per-cabin cap (decremented
    /// when sold — FR-INV-12). Upserts the cap record if missing (Q27=A), so
    /// catalog additions get a record on first sale. Errors
    /// `InsufficientAvailability` (409) when the remaining cap is too small.
    async fn consume_ancillary(
        &self,
        req: AncillaryConsumeRequest,
    ) -> Result<AncillaryCapData, StoreError>;
    /// Restore `units` to an ancillary cap (cancellation path, N7). Saturates
    /// at zero; errors only if the cap record does not exist.
    async fn restore_ancillary(
        &self,
        req: AncillaryConsumeRequest,
    ) -> Result<AncillaryCapData, StoreError>;
    async fn guardrails_get(&self) -> Result<Vec<GuardrailRecord>, StoreError>;
    async fn guardrails_put(
        &self,
        configs: Vec<GuardrailRecord>,
    ) -> Result<Vec<GuardrailRecord>, StoreError>;

    // -- N2: flight management (PRD §4.6.9, FR-FLT-01..05) ----------------

    /// Filtered, cursor-paginated flight list (OpenAPI `GET /v1/flights`).
    async fn list_flights(&self, query: &FlightListQuery) -> Result<FlightPage, StoreError>;
    async fn get_flight(&self, flight_id: Uuid) -> Result<Option<FlightData>, StoreError>;
    /// Create the flight leg and open Model C inventory records (buckets +
    /// pool) for each cabin in `total_seats`.
    async fn create_flight(&self, req: FlightCreateData) -> Result<FlightData, StoreError>;
    /// Schedule edit: updates the leg, re-derives inventory when cabin totals
    /// change (409 when infeasible) and emits `flight.schedule.changed` to
    /// the outbox for involuntary-servicing notification (FR-FLT-05; the
    /// publisher/consumer lands with N8).
    async fn update_flight(
        &self,
        flight_id: Uuid,
        req: FlightCreateData,
    ) -> Result<FlightData, StoreError>;
    /// Equipment swap (FR-FLT-04): re-validates the BR-01 invariant against
    /// the new cabin totals; `applied=false` + violations means the swap was
    /// rejected (handler maps to 422) and nothing was modified.
    async fn equipment_swap(
        &self,
        flight_id: Uuid,
        req: EquipmentSwapData,
    ) -> Result<SwapOutcome, StoreError>;

    // -- O&D allocations (OpenAPI /v1/od/allocations) ----------------------

    async fn list_od_allocations(
        &self,
        query: &OdAllocationListQuery,
    ) -> Result<OdAllocationPage, StoreError>;
    async fn get_od_allocation(
        &self,
        allocation_id: Uuid,
    ) -> Result<Option<OdAllocationData>, StoreError>;
    async fn create_od_allocation(
        &self,
        req: OdAllocationCreateData,
    ) -> Result<OdAllocationData, StoreError>;
    async fn update_od_allocation(
        &self,
        allocation_id: Uuid,
        req: OdAllocationUpdateData,
    ) -> Result<OdAllocationData, StoreError>;

    async fn reset(&self) -> Result<(), StoreError>;
}

pub fn default_guardrails() -> Vec<GuardrailRecord> {
    vec![GuardrailRecord {
        id: Some(DEMO_GUARDRAIL_ID),
        scope_type: "network".to_string(),
        scope_ref: None,
        capacity_cap_pct: 15,
        rate_limit_minutes: 30,
        lock_state: "unlocked".to_string(),
        locked_by: None,
        circuit_breaker_threshold: serde_json::json!({
            "max_auto_changes_per_hour": 6,
            "action": "pause_and_alert"
        }),
    }]
}

pub struct DemoFlightSeed {
    pub flight_id: Uuid,
    pub flight_number: &'static str,
    pub origin: &'static str,
    pub destination: &'static str,
    pub departure_time: &'static str,
    pub arrival_time: &'static str,
}

pub fn demo_flight_seeds() -> Vec<DemoFlightSeed> {
    vec![
        DemoFlightSeed {
            flight_id: DEMO_FLIGHT_ID,
            flight_number: "AX100",
            origin: "DEN",
            destination: "LAX",
            departure_time: "07:00",
            arrival_time: "09:45",
        },
        DemoFlightSeed {
            flight_id: DEMO_FLIGHT_ID_RETURN,
            flight_number: "AX101",
            origin: "LAX",
            destination: "DEN",
            departure_time: "09:15",
            arrival_time: "12:00",
        },
    ]
}

pub fn demo_bucket_specs() -> BTreeMap<String, Vec<(AttributeCombination, u32, u8)>> {
    // Typed attribute values (N3b): booleans are `json!(bool)`, enums are
    // `json!(str)`, matching the products/attributes catalog and the fixture
    // seed exactly — a stringified "false" would never match.
    let value = AttributeCombination::new(&[
        ("refundable", serde_json::json!(false)),
        ("fare_type", serde_json::json!("value")),
    ]);
    let flex = AttributeCombination::new(&[
        ("refundable", serde_json::json!(true)),
        ("fare_type", serde_json::json!("flex")),
    ]);
    let refundable = AttributeCombination::new(&[("refundable", serde_json::json!(true))]);
    let mut specs = BTreeMap::new();
    specs.insert(
        "Y".to_string(),
        vec![
            (value, 70, 1),
            (flex, 52, 2),
            (AttributeCombination::default(), 54, 3),
        ],
    );
    specs.insert(
        "W".to_string(),
        vec![
            (refundable.clone(), 6, 1),
            (AttributeCombination::default(), 6, 2),
        ],
    );
    specs.insert(
        "C".to_string(),
        vec![(refundable, 7, 1), (AttributeCombination::default(), 5, 2)],
    );
    specs
}

pub fn demo_cabin_totals() -> BTreeMap<String, u32> {
    BTreeMap::from([
        ("Y".to_string(), 176),
        ("W".to_string(), 12),
        ("C".to_string(), 12),
    ])
}

/// Pure validation shared by both backends (mirrors the `flights.rs`
/// precedent): rejects negative limits, empty cabins and non-object nesting
/// rules. Also rejects values exceeding the Postgres INTEGER column range
/// (i32::MAX) so both backends behave identically. Existence checks
/// (pair/leg) stay in the backends because they read store state; date
/// parsing happens in the handler.
pub fn validate_od_allocation_fields(
    cabin: &str,
    allocation_limit: i64,
    nesting_rule: Option<&serde_json::Value>,
) -> Result<(), StoreError> {
    if cabin.trim().is_empty() {
        return Err(StoreError::Invalid("cabin must not be empty".to_string()));
    }
    if allocation_limit < 0 {
        return Err(StoreError::Invalid(
            "allocation_limit must be non-negative".to_string(),
        ));
    }
    if allocation_limit > i32::MAX as i64 {
        return Err(StoreError::Invalid(
            "allocation_limit exceeds maximum allowed value".to_string(),
        ));
    }
    if let Some(rule) = nesting_rule {
        if !rule.is_object() {
            return Err(StoreError::Invalid(
                "nesting_rule must be a JSON object".to_string(),
            ));
        }
    }
    Ok(())
}

/// Whether an allocation window is in effect at `now`:
/// `[effective_from, effective_to)`; a null `effective_to` is open-ended.
pub fn allocation_in_effect(alloc: &OdAllocationData, now: DateTime<Utc>) -> bool {
    alloc.effective_from <= now
        && alloc
            .effective_to
            .is_none_or(|effective_to| now < effective_to)
}

/// The in-effect allocation for one (pair, leg, cabin) triple: latest
/// `effective_from` wins, tie-break highest `version`. Shared by both
/// backends so constrained availability cannot drift.
pub fn select_in_effect_allocation<'a>(
    allocations: &'a [OdAllocationData],
    od_pair_id: Uuid,
    leg_id: Uuid,
    cabin: &str,
    now: DateTime<Utc>,
) -> Option<&'a OdAllocationData> {
    allocations
        .iter()
        .filter(|a| {
            a.od_pair_id == od_pair_id
                && a.leg_id == leg_id
                && a.cabin == cabin
                && allocation_in_effect(a, now)
        })
        .max_by(|a, b| (a.effective_from, a.version).cmp(&(b.effective_from, b.version)))
}

/// Constrained availability for one leg: `None` unless both `od_pair_id` and
/// `cabin` are named; otherwise `min(sellable, limit)` when an allocation is
/// in effect, else `sellable`.
pub fn constrained_available(
    sellable: u32,
    od_pair_id: Option<Uuid>,
    cabin: Option<&str>,
    allocations: &[OdAllocationData],
    leg_id: Uuid,
    now: DateTime<Utc>,
) -> Option<u32> {
    let (pair_id, cabin) = (od_pair_id?, cabin?);
    match select_in_effect_allocation(allocations, pair_id, leg_id, cabin, now) {
        Some(alloc) => Some(sellable.min(alloc.allocation_limit)),
        None => Some(sellable),
    }
}

/// Shared offset pagination for allocation lists (decimal-offset cursor,
/// `next_cursor` null on the last page, limit clamped to 1..=200 with
/// default 50 — mirrors the flights convention adapted to the contract).
pub fn paginate_od_allocation_page<T>(
    mut items: Vec<T>,
    cursor: Option<&str>,
    limit: Option<i64>,
) -> Result<(Vec<T>, Option<String>), StoreError> {
    let limit = limit.unwrap_or(50).clamp(1, 200);
    let offset: i64 = match cursor {
        Some(cursor) => cursor
            .parse()
            .map_err(|_| StoreError::Invalid(format!("cursor '{cursor}' is not a valid offset")))?,
        None => 0,
    };
    if offset < 0 {
        return Err(StoreError::Invalid(
            "cursor must be a non-negative offset".to_string(),
        ));
    }
    let offset = offset as usize;
    let limit = limit as usize;
    let window: Vec<T> = if offset >= items.len() {
        Vec::new()
    } else {
        items.drain(offset..).take(limit + 1).collect()
    };
    let has_more = window.len() > limit;
    let next_cursor = if has_more {
        Some((offset + limit).to_string())
    } else {
        None
    };
    let mut page = window;
    page.truncate(limit);
    Ok((page, next_cursor))
}

pub struct MemoryStore {
    world: Mutex<WorldState>,
    guardrails: Mutex<Vec<GuardrailRecord>>,
    /// Flight metadata (number, schedule, airports, aircraft, totals, status).
    /// `WorldState` only carries ledgers, so N2 keeps the API-visible entity
    /// here. Lock order is always `flight_meta` → `world`.
    flight_meta: Mutex<BTreeMap<Uuid, FlightData>>,
    /// Per-cabin ancillary count caps keyed by (flight_id, cabin, product_id).
    /// Kept OUTSIDE `WorldState` so BR-01 seat sums are unaffected (Q27=A).
    /// Lock order: `flight_meta` → `world` → `ancillary_caps`.
    ancillary_caps: Mutex<BTreeMap<(Uuid, String, Uuid), MemoryAncillaryCap>>,
    /// OD pair ids (existence only — no pair CRUD in this slice).
    od_pairs: Mutex<std::collections::HashSet<Uuid>>,
    /// OD allocations by id. Lock order: after `flight_meta`.
    od_allocations: Mutex<BTreeMap<Uuid, OdAllocationData>>,
}

#[derive(Debug, Clone, Copy)]
struct MemoryAncillaryCap {
    total: u32,
    blocked: u32,
    held: u32,
    sold: u32,
    version: u64,
}

impl MemoryStore {
    pub fn new_seeded() -> Self {
        let store = Self {
            world: Mutex::new(WorldState::new()),
            guardrails: Mutex::new(default_guardrails()),
            flight_meta: Mutex::new(BTreeMap::new()),
            ancillary_caps: Mutex::new(BTreeMap::new()),
            od_pairs: Mutex::new(std::collections::HashSet::new()),
            od_allocations: Mutex::new(BTreeMap::new()),
        };
        store.seed().expect("seed demo flights");
        store
    }

    fn seed(&self) -> Result<(), StoreError> {
        // Lock order: flight_meta → world (same as every other path).
        {
            let mut meta = self.flight_meta.lock().unwrap();
            meta.clear();
            let now = Utc::now();
            for seed in demo_flight_seeds() {
                meta.insert(
                    seed.flight_id,
                    FlightData {
                        id: seed.flight_id,
                        flight_number: seed.flight_number.to_string(),
                        departure_date: NaiveDate::from_ymd_opt(2027, 1, 1)
                            .expect("valid demo date"),
                        departure_airport: seed.origin.to_string(),
                        arrival_airport: seed.destination.to_string(),
                        departure_time: NaiveTime::parse_from_str(seed.departure_time, "%H:%M")
                            .expect("valid demo time"),
                        arrival_time: NaiveTime::parse_from_str(seed.arrival_time, "%H:%M")
                            .expect("valid demo time"),
                        aircraft_type: "A321neo".to_string(),
                        total_seats: demo_cabin_totals(),
                        status: "active".to_string(),
                        created_at: now,
                        updated_at: now,
                    },
                );
            }
        }
        let mut world = self.world.lock().unwrap();
        *world = WorldState::new();
        let totals = demo_cabin_totals();
        let raw_specs = demo_bucket_specs();
        for seed in demo_flight_seeds() {
            let flight_suffix = if seed.flight_id == DEMO_FLIGHT_ID {
                0x0101
            } else {
                0x0102
            };
            let mut seed_map: BTreeMap<String, (u32, Vec<RecordSeed>)> = BTreeMap::new();
            for (cabin, entries) in &raw_specs {
                let cabin_idx: u8 = match cabin.as_str() {
                    "Y" => 1,
                    "W" => 2,
                    "C" => 3,
                    _ => 0,
                };
                let seeds: Vec<RecordSeed> = entries
                    .iter()
                    .map(|(combination, capacity, record_idx)| RecordSeed {
                        id: seed_record_id(flight_suffix, cabin_idx, *record_idx),
                        combination: if combination.0.is_empty() {
                            None
                        } else {
                            Some(combination.clone())
                        },
                        capacity: *capacity,
                        blocked: 0,
                        holds: 0,
                        confirmed: 0,
                        version: 1,
                    })
                    .collect();
                seed_map.insert(cabin.clone(), (totals[cabin], seeds));
            }
            world
                .add_flight_from_seeds(seed.flight_id, seed_map)
                .map_err(StoreError::from_inventory)?;
        }
        // Open per-cabin ancillary caps for the demo network (Q27=A: eager
        // opening at flight creation + fixture seed). Cleared first so
        // `reset()` returns consumed units to a clean state.
        self.ancillary_caps.lock().unwrap().clear();
        let cabins: Vec<String> = totals.keys().cloned().collect();
        for seed in demo_flight_seeds() {
            self.open_ancillary_caps(seed.flight_id, &cabins)?;
        }
        // Demo OD state (mirrors PostgresStore::seed): one DEN→LAX pair and
        // one in-effect allocation so constrained-availability tests are
        // deterministic on both backends. Cleared first so `reset()` drops
        // test-created rows.
        self.od_pairs.lock().unwrap().clear();
        self.od_pairs.lock().unwrap().insert(DEMO_OD_PAIR_ID);
        self.od_allocations.lock().unwrap().clear();
        self.od_allocations.lock().unwrap().insert(
            DEMO_ALLOCATION_ID,
            OdAllocationData {
                id: DEMO_ALLOCATION_ID,
                od_pair_id: DEMO_OD_PAIR_ID,
                leg_id: DEMO_FLIGHT_ID,
                cabin: "Y".to_string(),
                allocation_limit: 10,
                nesting_rule: serde_json::json!({}),
                effective_from: DateTime::parse_from_rfc3339("2020-01-01T00:00:00Z")
                    .expect("valid demo effective_from")
                    .with_timezone(&Utc),
                effective_to: None,
                updated_by: None,
                version: 1,
            },
        );
        Ok(())
    }

    /// Open ancillary cap records (total = product capacity_cap) for each
    /// cabin. Idempotent: existing records are left untouched so re-seeding
    /// does not reset consumed units.
    fn open_ancillary_caps(&self, flight_id: Uuid, cabins: &[String]) -> Result<(), StoreError> {
        let mut caps = self.ancillary_caps.lock().unwrap();
        for cabin in cabins {
            for (product_id, _code, cap) in demo_ancillary_products() {
                caps.entry((flight_id, cabin.clone(), product_id))
                    .or_insert(MemoryAncillaryCap {
                        total: cap,
                        blocked: 0,
                        held: 0,
                        sold: 0,
                        version: 1,
                    });
            }
        }
        Ok(())
    }
}

#[async_trait]
impl InventoryStore for MemoryStore {
    async fn availability(
        &self,
        itinerary: &[AvailabilityLegSpec],
    ) -> Result<AvailabilityResult, StoreError> {
        let now = Utc::now();
        let mut world = self.world.lock().unwrap();
        world.expire_due(now);
        let mut legs = Vec::new();
        let mut itinerary_available: Option<u32> = None;
        for spec in itinerary {
            let flight = world
                .flight(&spec.flight_id)
                .ok_or(StoreError::FlightNotFound(spec.flight_id))?;
            let records: Vec<RecordData> = flight
                .cabins
                .iter()
                .flat_map(|(cabin, ledger)| {
                    ledger.records().map(move |record| RecordData {
                        cabin: cabin.clone(),
                        id: record.id,
                        record_type: record.record_type,
                        combination: record.combination.as_ref().map(|c| c.0.clone()),
                        total_capacity: record.state.capacity,
                        available_seats: record.state.sellable(),
                        hold_seats: record.state.holds,
                        blocked_seats: record.state.blocked,
                        confirmed_seats: record.state.confirmed,
                        version: record.state.version,
                    })
                })
                .collect();
            let leg_available = match &spec.cabin {
                Some(cabin) => flight
                    .cabins
                    .get(cabin)
                    .ok_or_else(|| StoreError::CabinNotFound {
                        cabin: cabin.clone(),
                        flight_id: spec.flight_id,
                    })?
                    .records()
                    .map(|r| r.state.sellable())
                    .sum::<u32>(),
                None => flight
                    .cabins
                    .values()
                    .map(|ledger| ledger.records().map(|r| r.state.sellable()).sum::<u32>())
                    .sum::<u32>(),
            };
            itinerary_available =
                Some(itinerary_available.map_or(leg_available, |m| m.min(leg_available)));
            // OD-constrained value (Req 8): only when both pair and cabin are
            // named. Unknown pair in that case errors; pair without cabin is
            // ignored (null).
            let od_constrained_available = match (spec.od_pair_id, &spec.cabin) {
                (Some(pair_id), Some(cabin)) => {
                    // Lock order: world held here, od_* after — matches every
                    // other path that touches OD state.
                    let pairs = self.od_pairs.lock().unwrap();
                    if !pairs.contains(&pair_id) {
                        return Err(StoreError::OdPairNotFound(pair_id));
                    }
                    drop(pairs);
                    let allocs = self.od_allocations.lock().unwrap();
                    let all: Vec<OdAllocationData> = allocs.values().cloned().collect();
                    drop(allocs);
                    // `leg_available` is the cabin sellable here because a
                    // cabin was named (the cabin-specified arm above).
                    Some(
                        constrained_available(
                            leg_available,
                            Some(pair_id),
                            Some(cabin.as_str()),
                            &all,
                            spec.flight_id,
                            now,
                        )
                        .expect("pair and cabin both present"),
                    )
                }
                _ => None,
            };
            legs.push(AvailabilityLegRecord {
                flight_id: spec.flight_id,
                records,
                od_constrained_available,
            });
        }
        Ok(AvailabilityResult {
            legs,
            itinerary_available: itinerary_available.unwrap_or(0),
        })
    }

    async fn create_hold(&self, req: HoldRequest) -> Result<HoldRecord, StoreError> {
        let mut world = self.world.lock().unwrap();
        let now = Utc::now();
        world.expire_due(now);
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
        Ok(HoldRecord {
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
        })
    }

    async fn get_hold(&self, hold_id: Uuid) -> Result<Option<HoldRecord>, StoreError> {
        let mut world = self.world.lock().unwrap();
        world.expire_due(Utc::now());
        Ok(world.hold(&hold_id).map(|hold| HoldRecord {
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
        }))
    }

    async fn list_holds(&self, status: Option<&str>) -> Result<Vec<HoldRecord>, StoreError> {
        let mut world = self.world.lock().unwrap();
        world.expire_due(Utc::now());
        Ok(world
            .holds()
            .filter(|hold| status.is_none_or(|s| s == hold.status.as_str()))
            .map(|hold| HoldRecord {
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
            })
            .collect())
    }

    async fn confirm_hold(
        &self,
        hold_id: Uuid,
        order_id: Option<Uuid>,
    ) -> Result<HoldRecord, StoreError> {
        let mut world = self.world.lock().unwrap();
        world.expire_due(Utc::now());
        let hold = world
            .confirm_hold(hold_id)
            .map_err(StoreError::from_inventory)?;
        Ok(HoldRecord {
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
            created_by_order: order_id.or(hold.created_by_order),
        })
    }

    async fn release_hold(&self, hold_id: Uuid) -> Result<HoldRecord, StoreError> {
        let mut world = self.world.lock().unwrap();
        world.expire_due(Utc::now());
        let hold = world
            .release_hold(hold_id)
            .map_err(StoreError::from_inventory)?;
        Ok(HoldRecord {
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
        })
    }

    async fn list_ancillary_caps(
        &self,
        flight_id: Uuid,
    ) -> Result<Vec<AncillaryCapData>, StoreError> {
        // Fail fast if the flight is unknown (mirrors Postgres backend).
        {
            let meta = self.flight_meta.lock().unwrap();
            if !meta.contains_key(&flight_id) {
                return Err(StoreError::FlightNotFound(flight_id));
            }
        }
        let caps = self.ancillary_caps.lock().unwrap();
        let products = demo_ancillary_products();
        Ok(caps
            .iter()
            .filter(|((fid, _, _), _)| *fid == flight_id)
            .map(|((fid, cabin, product_id), cap)| {
                let code = products
                    .iter()
                    .find(|(pid, _, _)| pid == product_id)
                    .map(|(_, c, _)| c.to_string())
                    .unwrap_or_default();
                AncillaryCapData {
                    flight_id: *fid,
                    cabin: cabin.clone(),
                    product_id: *product_id,
                    product_code: code,
                    total_capacity: cap.total,
                    available_units: cap.total.saturating_sub(cap.blocked + cap.held + cap.sold),
                    held_units: cap.held,
                    sold_units: cap.sold,
                    blocked_units: cap.blocked,
                    version: cap.version,
                }
            })
            .collect())
    }

    async fn consume_ancillary(
        &self,
        req: AncillaryConsumeRequest,
    ) -> Result<AncillaryCapData, StoreError> {
        let mut caps = self.ancillary_caps.lock().unwrap();
        let key = (req.flight_id, req.cabin.clone(), req.product_id);
        // Upsert-if-missing (Q27=A): a catalog addition gets a record on first
        // sale, using the demo product's capacity_cap as the opening total.
        let entry = caps.entry(key).or_insert_with(|| {
            let cap = demo_ancillary_products()
                .into_iter()
                .find(|(pid, _, _)| *pid == req.product_id)
                .map(|(_, _, cap)| cap)
                .unwrap_or(0);
            MemoryAncillaryCap {
                total: cap,
                blocked: 0,
                held: 0,
                sold: 0,
                version: 1,
            }
        });
        let available = entry
            .total
            .saturating_sub(entry.blocked + entry.held + entry.sold);
        if req.units > available {
            return Err(StoreError::InsufficientAvailability {
                cabin: req.cabin.clone(),
                requested: req.units,
                available,
            });
        }
        entry.sold += req.units;
        entry.version += 1;
        let cap = *entry;
        Ok(AncillaryCapData {
            flight_id: req.flight_id,
            cabin: req.cabin.clone(),
            product_id: req.product_id,
            product_code: demo_ancillary_products()
                .into_iter()
                .find(|(pid, _, _)| *pid == req.product_id)
                .map(|(_, c, _)| c.to_string())
                .unwrap_or_default(),
            total_capacity: cap.total,
            available_units: cap.total.saturating_sub(cap.blocked + cap.held + cap.sold),
            held_units: cap.held,
            sold_units: cap.sold,
            blocked_units: cap.blocked,
            version: cap.version,
        })
    }

    async fn restore_ancillary(
        &self,
        req: AncillaryConsumeRequest,
    ) -> Result<AncillaryCapData, StoreError> {
        let mut caps = self.ancillary_caps.lock().unwrap();
        let key = (req.flight_id, req.cabin.clone(), req.product_id);
        let entry = caps.get_mut(&key).ok_or(StoreError::Invalid(format!(
            "no ancillary cap record for flight {} cabin {} product {}",
            req.flight_id, req.cabin, req.product_id
        )))?;
        entry.sold = entry.sold.saturating_sub(req.units);
        entry.version += 1;
        let cap = *entry;
        Ok(AncillaryCapData {
            flight_id: req.flight_id,
            cabin: req.cabin.clone(),
            product_id: req.product_id,
            product_code: demo_ancillary_products()
                .into_iter()
                .find(|(pid, _, _)| *pid == req.product_id)
                .map(|(_, c, _)| c.to_string())
                .unwrap_or_default(),
            total_capacity: cap.total,
            available_units: cap.total.saturating_sub(cap.blocked + cap.held + cap.sold),
            held_units: cap.held,
            sold_units: cap.sold,
            blocked_units: cap.blocked,
            version: cap.version,
        })
    }

    async fn guardrails_get(&self) -> Result<Vec<GuardrailRecord>, StoreError> {
        Ok(self.guardrails.lock().unwrap().clone())
    }

    async fn guardrails_put(
        &self,
        configs: Vec<GuardrailRecord>,
    ) -> Result<Vec<GuardrailRecord>, StoreError> {
        let mut guardrails = self.guardrails.lock().unwrap();
        for config in configs {
            match config.id {
                Some(id) => match guardrails.iter_mut().find(|g| g.id == Some(id)) {
                    Some(existing) => *existing = config,
                    None => guardrails.push(config),
                },
                None => guardrails.push(config),
            }
        }
        Ok(guardrails.clone())
    }

    async fn list_flights(&self, query: &FlightListQuery) -> Result<FlightPage, StoreError> {
        let meta = self.flight_meta.lock().unwrap();
        let mut items: Vec<FlightData> = meta
            .values()
            .filter(|flight| {
                query
                    .date_from
                    .is_none_or(|date| flight.departure_date >= date)
                    && query
                        .date_to
                        .is_none_or(|date| flight.departure_date <= date)
                    && query
                        .status
                        .as_deref()
                        .is_none_or(|status| status == flight.status)
                    && query
                        .origin
                        .as_deref()
                        .is_none_or(|origin| origin == flight.departure_airport)
                    && query
                        .destination
                        .as_deref()
                        .is_none_or(|dest| dest == flight.arrival_airport)
            })
            .cloned()
            .collect();
        items.sort_by(|a, b| {
            (a.departure_date, a.departure_time, &a.flight_number, a.id).cmp(&(
                b.departure_date,
                b.departure_time,
                &b.flight_number,
                b.id,
            ))
        });
        paginate_flight_page(items, query)
    }

    async fn get_flight(&self, flight_id: Uuid) -> Result<Option<FlightData>, StoreError> {
        Ok(self.flight_meta.lock().unwrap().get(&flight_id).cloned())
    }

    async fn create_flight(&self, req: FlightCreateData) -> Result<FlightData, StoreError> {
        validate_flight_create(&req)?;
        let id = Uuid::new_v4();
        let now = Utc::now();
        let data = FlightData {
            id,
            flight_number: req.flight_number.clone(),
            departure_date: req.departure_date,
            departure_airport: req.departure_airport.clone(),
            arrival_airport: req.arrival_airport.clone(),
            departure_time: req.departure_time,
            arrival_time: req.arrival_time,
            aircraft_type: req.aircraft_type.clone(),
            total_seats: req.total_seats.clone(),
            status: "scheduled".to_string(),
            created_at: now,
            updated_at: now,
        };
        // Lock order: flight_meta → world → ancillary_caps.
        let mut meta = self.flight_meta.lock().unwrap();
        let mut world = self.world.lock().unwrap();
        world
            .add_flight_from_seeds(id, open_seed_map(&data.total_seats))
            .map_err(StoreError::from_inventory)?;
        meta.insert(id, data.clone());
        let cabins: Vec<String> = data.total_seats.keys().cloned().collect();
        drop(world);
        drop(meta);
        self.open_ancillary_caps(id, &cabins)?;
        Ok(data)
    }

    async fn update_flight(
        &self,
        flight_id: Uuid,
        req: FlightCreateData,
    ) -> Result<FlightData, StoreError> {
        validate_flight_create(&req)?;
        // Lock order: flight_meta → world.
        let mut meta = self.flight_meta.lock().unwrap();
        let existing = meta
            .get(&flight_id)
            .cloned()
            .ok_or(StoreError::FlightNotFound(flight_id))?;
        let capacity_changed = existing.total_seats != req.total_seats;
        let mut world = self.world.lock().unwrap();
        if capacity_changed {
            let current = cabin_current_of(&world, flight_id)?;
            let (violations, adjustments) = plan_capacity_change(&current, &req.total_seats);
            if !violations.is_empty() {
                return Err(StoreError::Conflict(crate::flights::violation_summary(
                    &violations,
                )));
            }
            apply_adjustments(&mut world, flight_id, &adjustments)?;
        }
        let updated = FlightData {
            id: flight_id,
            flight_number: req.flight_number,
            departure_date: req.departure_date,
            departure_airport: req.departure_airport,
            arrival_airport: req.arrival_airport,
            departure_time: req.departure_time,
            arrival_time: req.arrival_time,
            aircraft_type: req.aircraft_type,
            total_seats: req.total_seats,
            status: existing.status,
            created_at: existing.created_at,
            updated_at: Utc::now(),
        };
        meta.insert(flight_id, updated.clone());
        Ok(updated)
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
        // Lock order: flight_meta → world.
        let mut meta = self.flight_meta.lock().unwrap();
        let existing = meta
            .get(&flight_id)
            .cloned()
            .ok_or(StoreError::FlightNotFound(flight_id))?;
        let mut world = self.world.lock().unwrap();
        let current = cabin_current_of(&world, flight_id)?;
        let (violations, adjustments) = plan_capacity_change(&current, &req.total_seats);
        if !violations.is_empty() {
            // Rejected: nothing modified (contract 422 semantics).
            return Ok(SwapOutcome {
                applied: false,
                invariant_violations: violations,
                recalculated_flights: 0,
            });
        }
        apply_adjustments(&mut world, flight_id, &adjustments)?;
        let updated = FlightData {
            aircraft_type: req.aircraft_type,
            total_seats: req.total_seats,
            updated_at: Utc::now(),
            ..existing
        };
        meta.insert(flight_id, updated);
        Ok(SwapOutcome {
            applied: true,
            invariant_violations: Vec::new(),
            recalculated_flights: 1,
        })
    }

    async fn list_od_allocations(
        &self,
        query: &OdAllocationListQuery,
    ) -> Result<OdAllocationPage, StoreError> {
        let allocs = self.od_allocations.lock().unwrap();
        let mut items: Vec<OdAllocationData> = allocs
            .values()
            .filter(|a| {
                query
                    .od_pair_id
                    .is_none_or(|pair_id| a.od_pair_id == pair_id)
            })
            .cloned()
            .collect();
        items.sort_by_key(|a| (a.effective_from, a.id));
        let (page, next_cursor) =
            paginate_od_allocation_page(items, query.cursor.as_deref(), query.limit)?;
        Ok(OdAllocationPage {
            items: page,
            next_cursor,
        })
    }

    async fn get_od_allocation(
        &self,
        allocation_id: Uuid,
    ) -> Result<Option<OdAllocationData>, StoreError> {
        Ok(self
            .od_allocations
            .lock()
            .unwrap()
            .get(&allocation_id)
            .cloned())
    }

    async fn create_od_allocation(
        &self,
        req: OdAllocationCreateData,
    ) -> Result<OdAllocationData, StoreError> {
        validate_od_allocation_fields(&req.cabin, req.allocation_limit, req.nesting_rule.as_ref())?;
        {
            let pairs = self.od_pairs.lock().unwrap();
            if !pairs.contains(&req.od_pair_id) {
                return Err(StoreError::OdPairNotFound(req.od_pair_id));
            }
        }
        {
            let meta = self.flight_meta.lock().unwrap();
            if !meta.contains_key(&req.leg_id) {
                return Err(StoreError::Invalid(format!(
                    "unknown leg_id {}",
                    req.leg_id
                )));
            }
        }
        let effective_from = req.effective_from.unwrap_or_else(Utc::now);
        let mut allocs = self.od_allocations.lock().unwrap();
        if allocs.values().any(|a| {
            a.od_pair_id == req.od_pair_id
                && a.leg_id == req.leg_id
                && a.cabin == req.cabin
                && a.effective_from == effective_from
        }) {
            return Err(StoreError::Conflict(format!(
                "allocation already exists for pair {} leg {} cabin {} effective_from {}",
                req.od_pair_id, req.leg_id, req.cabin, effective_from
            )));
        }
        let data = OdAllocationData {
            id: Uuid::new_v4(),
            od_pair_id: req.od_pair_id,
            leg_id: req.leg_id,
            cabin: req.cabin.clone(),
            allocation_limit: req.allocation_limit as u32,
            nesting_rule: req.nesting_rule.unwrap_or_else(|| serde_json::json!({})),
            effective_from,
            effective_to: req.effective_to,
            updated_by: None,
            version: 1,
        };
        allocs.insert(data.id, data.clone());
        Ok(data)
    }

    async fn update_od_allocation(
        &self,
        allocation_id: Uuid,
        req: OdAllocationUpdateData,
    ) -> Result<OdAllocationData, StoreError> {
        let mut allocs = self.od_allocations.lock().unwrap();
        let existing = allocs
            .get(&allocation_id)
            .cloned()
            .ok_or(StoreError::AllocationNotFound(allocation_id))?;
        if req.expected_version != existing.version {
            return Err(StoreError::Conflict(format!(
                "stale version {expected} for allocation {allocation_id} (current {})",
                existing.version,
                expected = req.expected_version
            )));
        }
        // Validate incoming allocation_limit (if present) as i64 BEFORE any cast.
        if let Some(limit) = req.allocation_limit {
            validate_od_allocation_fields(&existing.cabin, limit, req.nesting_rule.as_ref())?;
        }
        let merged = OdAllocationData {
            od_pair_id: req.od_pair_id.unwrap_or(existing.od_pair_id),
            leg_id: req.leg_id.unwrap_or(existing.leg_id),
            cabin: req.cabin.clone().unwrap_or(existing.cabin.clone()),
            allocation_limit: req
                .allocation_limit
                .map(|v| v as u32)
                .unwrap_or(existing.allocation_limit),
            nesting_rule: req
                .nesting_rule
                .clone()
                .unwrap_or(existing.nesting_rule.clone()),
            effective_from: req.effective_from.unwrap_or(existing.effective_from),
            effective_to: req.effective_to.unwrap_or(existing.effective_to),
            ..existing.clone()
        };
        // Validate the merged row (same rules as create) before writing.
        validate_od_allocation_fields(
            &merged.cabin,
            merged.allocation_limit as i64,
            Some(&merged.nesting_rule),
        )?;
        {
            let pairs = self.od_pairs.lock().unwrap();
            if !pairs.contains(&merged.od_pair_id) {
                return Err(StoreError::OdPairNotFound(merged.od_pair_id));
            }
        }
        {
            let meta = self.flight_meta.lock().unwrap();
            if !meta.contains_key(&merged.leg_id) {
                return Err(StoreError::Invalid(format!(
                    "unknown leg_id {}",
                    merged.leg_id
                )));
            }
        }
        if allocs.values().any(|a| {
            a.id != allocation_id
                && a.od_pair_id == merged.od_pair_id
                && a.leg_id == merged.leg_id
                && a.cabin == merged.cabin
                && a.effective_from == merged.effective_from
        }) {
            return Err(StoreError::Conflict(format!(
                "allocation already exists for pair {} leg {} cabin {} effective_from {}",
                merged.od_pair_id, merged.leg_id, merged.cabin, merged.effective_from
            )));
        }
        let updated = OdAllocationData {
            version: existing.version + 1,
            ..merged
        };
        allocs.insert(allocation_id, updated.clone());
        Ok(updated)
    }

    async fn reset(&self) -> Result<(), StoreError> {
        *self.guardrails.lock().unwrap() = default_guardrails();
        self.seed()
    }
}

/// Shared offset pagination for in-memory flight lists (same convention as
/// the Postgres backend: decimal-offset cursor, `next_cursor` null on the
/// last page, limit clamped to 1..=500 with default 50).
fn paginate_flight_page(
    mut items: Vec<FlightData>,
    query: &FlightListQuery,
) -> Result<FlightPage, StoreError> {
    let limit = query.limit.unwrap_or(50).clamp(1, 500);
    let offset: i64 = match query.cursor.as_deref() {
        Some(cursor) => cursor
            .parse()
            .map_err(|_| StoreError::Invalid(format!("cursor '{cursor}' is not a valid offset")))?,
        None => 0,
    };
    if offset < 0 {
        return Err(StoreError::Invalid(
            "cursor must be a non-negative offset".to_string(),
        ));
    }
    let offset = offset as usize;
    let limit = limit as usize;
    // Guard: `drain` panics when the start index exceeds the length; a
    // cursor past the end is simply an empty last page (Postgres OFFSET
    // behaves the same way).
    let window: Vec<FlightData> = if offset >= items.len() {
        Vec::new()
    } else {
        items.drain(offset..).take(limit + 1).collect()
    };
    items = window;
    let has_more = items.len() > limit;
    let next_cursor = if has_more {
        Some((offset + limit).to_string())
    } else {
        None
    };
    items.truncate(limit);
    Ok(FlightPage { items, next_cursor })
}

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<dyn InventoryStore>,
    /// Concrete Postgres backend, when running against Postgres. Used by the
    /// hold-expiry sweeper (N3c) which needs Postgres-specific methods
    /// (`sweep_holds`). `None` for the in-memory backend.
    pub postgres: Option<Arc<crate::postgres::PostgresStore>>,
}

impl AppState {
    pub fn memory() -> Self {
        Self {
            store: Arc::new(MemoryStore::new_seeded()),
            postgres: None,
        }
    }

    /// Connect to Postgres, optionally attaching the Redis hold cache (Q5).
    /// If `REDIS_URL` is unset or Redis is unreachable, the service degrades
    /// gracefully to Postgres-only holds (the durable source of truth) — the
    /// sweeper reconciles and the TTL cache is simply absent.
    pub async fn postgres(url: &str) -> Result<Self, StoreError> {
        let redis_url = std::env::var("REDIS_URL").ok();
        let store =
            crate::postgres::PostgresStore::connect_with_redis(url, redis_url.as_deref()).await?;
        let postgres = Arc::new(store);
        Ok(Self {
            store: postgres.clone(),
            postgres: Some(postgres),
        })
    }
}
