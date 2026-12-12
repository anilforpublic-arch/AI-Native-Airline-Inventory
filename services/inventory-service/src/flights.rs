//! N2 — Flight management domain logic (PRD §4.6.9, FR-FLT-01..05).
//!
//! Pure planning helpers shared by `MemoryStore` and `PostgresStore` so both
//! backends enforce identical semantics:
//!
//! * **Opening inventory (FR-FLT-02):** creating a flight opens Model C
//!   records — attribute buckets plus the cabin overflow pool (PRD §3.2.1).
//!   Default bucket splits mirror the seed fixture's `inventory_bootstrap`
//!   (Y: value 40% / flex 30%; W: premium_flex 50%; C: business_flex 60%;
//!   pool = remainder). Attribute values are typed JSON (`serde_json::Value`,
//!   N3b): booleans stay booleans, so the Q26=A native matcher compares the
//!   same types on both sides of every match.
//! * **Capacity changes (FR-FLT-04/05):** schedule edits and equipment swaps
//!   re-derive the pool so `Σ buckets + pool == cabin_total` (the BR-01
//!   invariant enforced by `CabinLedger::check_floor` + `WorldState::
//!   check_invariants`). A change is infeasible when buckets alone exceed the
//!   new cabin total (operator must reduce buckets first — contract 422 /
//!   PUT 409), when committed seats (blocked + active holds + confirmed)
//!   exceed the new total, or when the resized pool would drop below its own
//!   committed seats.
//!
//! Everything here is deterministic and side-effect free; DB/mutex work lives
//! in the store implementations.

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use std::collections::BTreeMap;
use uuid::Uuid;

use inventory_core::{AttributeCombination, CabinLedger, RecordSeed, WorldState};

use crate::store::StoreError;

/// Flight entity as persisted (0001 `flights`) and served by the API.
#[derive(Debug, Clone)]
pub struct FlightData {
    pub id: Uuid,
    pub flight_number: String,
    pub departure_date: NaiveDate,
    pub departure_airport: String,
    pub arrival_airport: String,
    pub departure_time: NaiveTime,
    pub arrival_time: NaiveTime,
    pub aircraft_type: String,
    pub total_seats: BTreeMap<String, u32>,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Mutating flight payload (OpenAPI `FlightCreate`). `arrival_time` and
/// `total_seats` are required by the API even though the contract's required
/// list omitted them (the DB columns are NOT NULL and opening inventory needs
/// the cabin map); the contract was aligned in N2.
#[derive(Debug, Clone)]
pub struct FlightCreateData {
    pub flight_number: String,
    pub departure_date: NaiveDate,
    pub departure_airport: String,
    pub arrival_airport: String,
    pub departure_time: NaiveTime,
    pub arrival_time: NaiveTime,
    pub aircraft_type: String,
    pub total_seats: BTreeMap<String, u32>,
}

/// List filters (OpenAPI `GET /v1/flights` query params + PRD route filter).
/// `cursor` is an opaque decimal offset (same convention as the rest of the
/// API: `next_cursor` is null on the last page).
#[derive(Debug, Clone, Default)]
pub struct FlightListQuery {
    pub cursor: Option<String>,
    pub limit: Option<i64>,
    pub date_from: Option<NaiveDate>,
    pub date_to: Option<NaiveDate>,
    pub status: Option<String>,
    pub origin: Option<String>,
    pub destination: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FlightPage {
    pub items: Vec<FlightData>,
    pub next_cursor: Option<String>,
}

/// OpenAPI `EquipmentSwapRequest`.
#[derive(Debug, Clone)]
pub struct EquipmentSwapData {
    pub aircraft_type: String,
    pub total_seats: BTreeMap<String, u32>,
    pub reason: Option<String>,
}

/// One infeasibility found while planning a capacity change (OpenAPI
/// `EquipmentSwapResult.invariant_violations[]` item).
#[derive(Debug, Clone)]
pub struct SwapViolation {
    pub cabin: String,
    pub bucket_sum_plus_pool: u32,
    pub new_cabin_total: u32,
    pub message: String,
}

/// OpenAPI `EquipmentSwapResult`. `applied=false` carries the violation list
/// (handler maps it to 422); `recalculated_flights` counts flights whose
/// inventory was re-derived — 1 for the swapped flight, 0 when rejected.
#[derive(Debug, Clone)]
pub struct SwapOutcome {
    pub applied: bool,
    pub invariant_violations: Vec<SwapViolation>,
    pub recalculated_flights: u32,
}

/// One record to open for a cabin (bucket with attribute combination, or the
/// cabin overflow pool with `combination: None`). Attribute values are typed
/// (N3b): booleans stay booleans, enums stay strings.
#[derive(Debug, Clone)]
pub struct OpenRecord {
    pub combination: Option<BTreeMap<String, serde_json::Value>>,
    pub capacity: u32,
    pub is_pool: bool,
}

/// Per-cabin snapshot used to plan a capacity change.
#[derive(Debug, Clone)]
pub struct CabinCurrent {
    pub cabin: String,
    pub bucket_sum: u32,
    pub pool_capacity: u32,
    pub pool_committed: u32,
    pub committed: u32,
}

/// What the store must do to one cabin when totals change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapacityAction {
    /// Keep buckets, resize the pool to the given capacity.
    AdjustPool(u32),
    /// Cabin not previously open — open it pool-first with default splits.
    OpenCabin(u32),
    /// Cabin dropped from the layout (only planned when nothing is committed).
    RemoveCabin,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CabinAdjustment {
    pub cabin: String,
    pub action: CapacityAction,
}

/// Default attribute-bucket split percentages per cabin, mirroring
/// `fixtures/seed-network.json` `inventory_bootstrap.splits`. Cabins outside
/// this table open pool-only (100% overflow). Values are typed (N3b) so they
/// match the fixture and products catalog exactly: `refundable` is a boolean,
/// `fare_type` a string enum.
pub fn default_bucket_splits(cabin: &str) -> Vec<(BTreeMap<String, serde_json::Value>, u32)> {
    let mut splits = Vec::new();
    match cabin {
        "Y" => {
            splits.push((
                BTreeMap::from([
                    ("refundable".to_string(), serde_json::json!(false)),
                    ("fare_type".to_string(), serde_json::json!("value")),
                ]),
                40,
            ));
            splits.push((
                BTreeMap::from([
                    ("refundable".to_string(), serde_json::json!(true)),
                    ("fare_type".to_string(), serde_json::json!("flex")),
                ]),
                30,
            ));
        }
        "W" => splits.push((
            BTreeMap::from([("fare_type".to_string(), serde_json::json!("premium_flex"))]),
            50,
        )),
        "C" => splits.push((
            BTreeMap::from([("fare_type".to_string(), serde_json::json!("business_flex"))]),
            60,
        )),
        _ => {}
    }
    splits
}

/// Model C opening layout for one cabin: buckets (floored percentages,
/// deterministic order) followed by the overflow pool taking the remainder,
/// so `Σ capacities == cabin_total` exactly (BR-01).
pub fn open_cabin_records(cabin: &str, cabin_total: u32) -> Vec<OpenRecord> {
    let mut records = Vec::new();
    let mut bucket_sum = 0u32;
    for (combination, pct) in default_bucket_splits(cabin) {
        let capacity = cabin_total.saturating_mul(pct) / 100;
        bucket_sum = bucket_sum.saturating_add(capacity);
        records.push(OpenRecord {
            combination: Some(combination),
            capacity,
            is_pool: false,
        });
    }
    records.push(OpenRecord {
        combination: None,
        capacity: cabin_total.saturating_sub(bucket_sum),
        is_pool: true,
    });
    records
}

pub fn validate_airport(code: &str) -> Result<(), StoreError> {
    if code.len() == 3 && code.chars().all(|c| c.is_ascii_uppercase()) {
        Ok(())
    } else {
        Err(StoreError::Invalid(format!(
            "airport '{code}' must be three uppercase IATA letters"
        )))
    }
}

/// Shared validation for POST/PUT `/v1/flights`.
pub fn validate_flight_create(req: &FlightCreateData) -> Result<(), StoreError> {
    if req.flight_number.trim().is_empty() {
        return Err(StoreError::Invalid(
            "flight_number must not be empty".to_string(),
        ));
    }
    validate_airport(&req.departure_airport)?;
    validate_airport(&req.arrival_airport)?;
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
    for (cabin, total) in &req.total_seats {
        if cabin.trim().is_empty() {
            return Err(StoreError::Invalid(
                "cabin codes must not be empty".to_string(),
            ));
        }
        if *total == 0 {
            return Err(StoreError::Invalid(format!(
                "cabin {cabin} total must be positive (remove the cabin instead)"
            )));
        }
    }
    Ok(())
}

/// Plan a capacity change (schedule edit or equipment swap) across all
/// cabins. Returns every violation found plus the adjustments to apply when
/// the plan is feasible (`violations.is_empty()`).
///
/// Rules per cabin (new_total = requested total, 0 when the cabin is dropped):
/// 1. `bucket_sum > new_total` → infeasible: buckets alone exceed the new
///    cabin total; the operator must reduce/remove buckets first (contract
///    422 wording, PRD §4.6.9).
/// 2. `committed > new_total` → infeasible: blocked + active holds +
///    confirmed seats cannot fit.
/// 3. `pool_committed > new_pool` → infeasible: the resized pool would go
///    below its own committed seats (per-record floor, BR-01).
/// 4. Otherwise the pool absorbs the delta (`new_pool = new_total -
///    bucket_sum`), a dropped cabin is removed only when completely empty,
///    and a brand-new cabin opens with default splits.
pub fn plan_capacity_change(
    current: &[CabinCurrent],
    new_totals: &BTreeMap<String, u32>,
) -> (Vec<SwapViolation>, Vec<CabinAdjustment>) {
    let mut violations = Vec::new();
    let mut adjustments = Vec::new();

    let mut cabins: Vec<&str> = current.iter().map(|c| c.cabin.as_str()).collect();
    for cabin in new_totals.keys() {
        if !cabins.contains(&cabin.as_str()) {
            cabins.push(cabin.as_str());
        }
    }
    cabins.sort();
    cabins.dedup();

    for cabin in cabins {
        let cur = current.iter().find(|c| c.cabin == cabin);
        let new_total = new_totals.get(cabin).copied().unwrap_or(0);
        let (bucket_sum, pool_capacity, pool_committed, committed) = cur
            .map(|c| (c.bucket_sum, c.pool_capacity, c.pool_committed, c.committed))
            .unwrap_or((0, 0, 0, 0));
        let current_sum = bucket_sum + pool_capacity;

        if bucket_sum > new_total {
            violations.push(SwapViolation {
                cabin: cabin.to_string(),
                bucket_sum_plus_pool: current_sum,
                new_cabin_total: new_total,
                message: format!(
                    "bucket allocations sum to {bucket_sum}, which exceeds the new cabin total {new_total}; reduce or remove buckets before applying the change"
                ),
            });
            continue;
        }
        if committed > new_total {
            violations.push(SwapViolation {
                cabin: cabin.to_string(),
                bucket_sum_plus_pool: current_sum,
                new_cabin_total: new_total,
                message: format!(
                    "new cabin total {new_total} is below committed seats {committed} (blocked + active holds + confirmed)"
                ),
            });
            continue;
        }
        let new_pool = new_total - bucket_sum;
        match cur {
            Some(cur) => {
                if pool_committed > new_pool {
                    violations.push(SwapViolation {
                        cabin: cabin.to_string(),
                        bucket_sum_plus_pool: current_sum,
                        new_cabin_total: new_total,
                        message: format!(
                            "pool holds {pool_committed} committed seats but the resized pool capacity would be {new_pool}"
                        ),
                    });
                    continue;
                }
                adjustments.push(CabinAdjustment {
                    cabin: cabin.to_string(),
                    action: if new_total == 0 {
                        CapacityAction::RemoveCabin
                    } else {
                        CapacityAction::AdjustPool(new_pool)
                    },
                });
            }
            None => {
                if new_total > 0 {
                    adjustments.push(CabinAdjustment {
                        cabin: cabin.to_string(),
                        action: CapacityAction::OpenCabin(new_total),
                    });
                }
            }
        }
    }
    (violations, adjustments)
}

/// One-line summary of violations for 409/400 error messages.
pub fn violation_summary(violations: &[SwapViolation]) -> String {
    violations
        .iter()
        .map(|v| format!("cabin {}: {}", v.cabin, v.message))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Fresh Model C opening seeds per cabin (random record ids, empty ledgers),
/// used by `MemoryStore::create_flight` and the in-memory swap/open paths.
pub fn open_seed_map(totals: &BTreeMap<String, u32>) -> BTreeMap<String, (u32, Vec<RecordSeed>)> {
    let mut map = BTreeMap::new();
    for (cabin, total) in totals {
        let seeds = open_cabin_records(cabin, *total)
            .into_iter()
            .map(|rec| RecordSeed {
                id: Uuid::new_v4(),
                combination: rec.combination.map(AttributeCombination),
                capacity: rec.capacity,
                blocked: 0,
                holds: 0,
                confirmed: 0,
                version: 1,
            })
            .collect();
        map.insert(cabin.clone(), (*total, seeds));
    }
    map
}

/// Per-cabin snapshot of an in-memory flight's ledgers (input to
/// [`plan_capacity_change`]).
pub fn cabin_current_of(
    world: &WorldState,
    flight_id: Uuid,
) -> Result<Vec<CabinCurrent>, StoreError> {
    let flight = world
        .flight(&flight_id)
        .ok_or(StoreError::FlightNotFound(flight_id))?;
    Ok(flight
        .cabins
        .iter()
        .map(|(cabin, ledger)| {
            let bucket_sum: u32 = ledger.buckets.iter().map(|b| b.state.capacity).sum();
            let pool_committed =
                ledger.pool.state.blocked + ledger.pool.state.holds + ledger.pool.state.confirmed;
            let committed: u32 = ledger
                .records()
                .map(|r| r.state.blocked + r.state.holds + r.state.confirmed)
                .sum();
            CabinCurrent {
                cabin: cabin.clone(),
                bucket_sum,
                pool_capacity: ledger.pool.state.capacity,
                pool_committed,
                committed,
            }
        })
        .collect())
}

/// Apply a feasible capacity-change plan to an in-memory flight: resize the
/// pool (buckets untouched), open a new cabin with default splits, or remove
/// a fully empty dropped cabin. `WorldState::check_invariants` still holds
/// afterwards (`Σ capacities == cabin_total` per cabin is maintained by the
/// pool resize).
pub fn apply_adjustments(
    world: &mut WorldState,
    flight_id: Uuid,
    adjustments: &[CabinAdjustment],
) -> Result<(), StoreError> {
    for adj in adjustments {
        let flight = world
            .flight_mut(&flight_id)
            .ok_or(StoreError::FlightNotFound(flight_id))?;
        match &adj.action {
            CapacityAction::AdjustPool(new_pool) => {
                let ledger = flight.cabins.get_mut(&adj.cabin).ok_or_else(|| {
                    StoreError::Internal(format!("missing ledger {}/{}", flight_id, adj.cabin))
                })?;
                let bucket_sum: u32 = ledger.buckets.iter().map(|b| b.state.capacity).sum();
                ledger.pool.state.capacity = *new_pool;
                ledger.pool.state.version += 1;
                ledger.cabin_total = bucket_sum + *new_pool;
            }
            CapacityAction::OpenCabin(total) => {
                let seeds = open_cabin_records(&adj.cabin, *total)
                    .into_iter()
                    .map(|rec| RecordSeed {
                        id: Uuid::new_v4(),
                        combination: rec.combination.map(AttributeCombination),
                        capacity: rec.capacity,
                        blocked: 0,
                        holds: 0,
                        confirmed: 0,
                        version: 1,
                    })
                    .collect();
                let ledger = CabinLedger::from_seeds(adj.cabin.clone(), *total, seeds)
                    .map_err(StoreError::from_inventory)?;
                flight.cabins.insert(adj.cabin.clone(), ledger);
            }
            CapacityAction::RemoveCabin => {
                flight.cabins.remove(&adj.cabin);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cur(
        cabin: &str,
        bucket_sum: u32,
        pool_capacity: u32,
        pool_committed: u32,
        committed: u32,
    ) -> CabinCurrent {
        CabinCurrent {
            cabin: cabin.to_string(),
            bucket_sum,
            pool_capacity,
            pool_committed,
            committed,
        }
    }

    #[test]
    fn open_layout_matches_fixture_math() {
        // A321neo Y=176 with 40/30 splits: 70 + 52 buckets, 54 pool (the
        // numbers run.sh asserts against the seeded network).
        let y = open_cabin_records("Y", 176);
        assert_eq!(y.len(), 3);
        assert_eq!(y[0].capacity, 70);
        assert_eq!(y[1].capacity, 52);
        assert!(y[2].is_pool && y[2].capacity == 54);
        assert_eq!(y.iter().map(|r| r.capacity).sum::<u32>(), 176);
        // W=12 @50%: 6 + 6; C=12 @60%: 7 + 5 (E175/A321neo fixture math).
        let w = open_cabin_records("W", 12);
        assert_eq!(w[0].capacity, 6);
        assert_eq!(w[1].capacity, 6);
        let c = open_cabin_records("C", 12);
        assert_eq!(c[0].capacity, 7);
        assert_eq!(c[1].capacity, 5);
        // Unknown cabin: pool only.
        let z = open_cabin_records("Z", 10);
        assert_eq!(z.len(), 1);
        assert!(z[0].is_pool && z[0].capacity == 10);
        // Every layout sums exactly to the cabin total (BR-01 opening side).
        for (cabin, total) in [("Y", 176), ("W", 12), ("C", 12), ("Z", 9), ("Y", 1)] {
            let records = open_cabin_records(cabin, total);
            assert_eq!(
                records.iter().map(|r| r.capacity).sum::<u32>(),
                total,
                "cabin {cabin} total {total}"
            );
            assert_eq!(records.iter().filter(|r| r.is_pool).count(), 1);
        }
    }

    #[test]
    fn plan_grows_and_shrinks_pool() {
        let current = vec![cur("Y", 122, 54, 0, 10)];
        let (violations, adjustments) =
            plan_capacity_change(&current, &BTreeMap::from([("Y".to_string(), 200)]));
        assert!(violations.is_empty());
        assert_eq!(
            adjustments,
            vec![CabinAdjustment {
                cabin: "Y".to_string(),
                action: CapacityAction::AdjustPool(78),
            }]
        );

        let (violations, adjustments) =
            plan_capacity_change(&current, &BTreeMap::from([("Y".to_string(), 150)]));
        assert!(violations.is_empty());
        assert_eq!(adjustments[0].action, CapacityAction::AdjustPool(28));
    }

    #[test]
    fn plan_rejects_bucket_overflow() {
        // Swap down to a 76-seat E175 while Y buckets alone sum to 122.
        let current = vec![cur("Y", 122, 54, 0, 0)];
        let (violations, adjustments) =
            plan_capacity_change(&current, &BTreeMap::from([("Y".to_string(), 76)]));
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].cabin, "Y");
        assert_eq!(violations[0].bucket_sum_plus_pool, 176);
        assert_eq!(violations[0].new_cabin_total, 76);
        assert!(adjustments.is_empty());
    }

    #[test]
    fn plan_rejects_below_committed() {
        let current = vec![cur("Y", 122, 54, 0, 180)];
        let (violations, _) =
            plan_capacity_change(&current, &BTreeMap::from([("Y".to_string(), 170)]));
        assert_eq!(violations.len(), 1);
        assert!(violations[0].message.contains("committed seats 180"));
    }

    #[test]
    fn plan_rejects_pool_committed_overflow() {
        // Pool carries 60 committed seats; resizing it to 28 breaks the floor.
        let current = vec![cur("Y", 122, 54, 60, 60)];
        let (violations, _) =
            plan_capacity_change(&current, &BTreeMap::from([("Y".to_string(), 150)]));
        assert_eq!(violations.len(), 1);
        assert!(violations[0]
            .message
            .contains("resized pool capacity would be 28"));
    }

    #[test]
    fn plan_removes_only_empty_cabins() {
        let current = vec![
            cur("Y", 122, 54, 0, 0),
            cur("C", 0, 5, 0, 0), // pool-only cabin, nothing committed
        ];
        let (violations, adjustments) =
            plan_capacity_change(&current, &BTreeMap::from([("Y".to_string(), 176)]));
        assert!(violations.is_empty());
        // Cabins are processed in alphabetical order (C before Y).
        assert_eq!(
            adjustments,
            vec![
                CabinAdjustment {
                    cabin: "C".to_string(),
                    action: CapacityAction::RemoveCabin,
                },
                CabinAdjustment {
                    cabin: "Y".to_string(),
                    action: CapacityAction::AdjustPool(54),
                },
            ]
        );

        // A cabin with buckets cannot simply disappear.
        let current = vec![cur("C", 7, 5, 0, 0)];
        let (violations, _) = plan_capacity_change(&current, &BTreeMap::new());
        assert_eq!(violations.len(), 1);
        assert!(violations[0]
            .message
            .contains("exceeds the new cabin total 0"));
    }

    #[test]
    fn plan_opens_new_cabin() {
        let current = vec![cur("Y", 122, 54, 0, 0)];
        let (violations, adjustments) = plan_capacity_change(
            &current,
            &BTreeMap::from([("Y".to_string(), 176), ("W".to_string(), 12)]),
        );
        assert!(violations.is_empty());
        assert_eq!(
            adjustments,
            vec![
                CabinAdjustment {
                    cabin: "W".to_string(),
                    action: CapacityAction::OpenCabin(12),
                },
                CabinAdjustment {
                    cabin: "Y".to_string(),
                    action: CapacityAction::AdjustPool(54),
                },
            ]
        );
    }

    #[test]
    fn create_validation_rejects_bad_input() {
        let mut base = FlightCreateData {
            flight_number: "AX900".to_string(),
            departure_date: NaiveDate::from_ymd_opt(2027, 2, 1).unwrap(),
            departure_airport: "DEN".to_string(),
            arrival_airport: "LAS".to_string(),
            departure_time: NaiveTime::from_hms_opt(6, 0, 0).unwrap(),
            arrival_time: NaiveTime::from_hms_opt(8, 30, 0).unwrap(),
            aircraft_type: "A321neo".to_string(),
            total_seats: BTreeMap::from([("Y".to_string(), 176)]),
        };
        assert!(validate_flight_create(&base).is_ok());
        base.departure_airport = "den".to_string();
        assert!(matches!(
            validate_flight_create(&base),
            Err(StoreError::Invalid(_))
        ));
        base.departure_airport = "DEN".to_string();
        base.flight_number = "  ".to_string();
        assert!(matches!(
            validate_flight_create(&base),
            Err(StoreError::Invalid(_))
        ));
        base.flight_number = "AX900".to_string();
        base.total_seats = BTreeMap::new();
        assert!(matches!(
            validate_flight_create(&base),
            Err(StoreError::Invalid(_))
        ));
        base.total_seats = BTreeMap::from([("Y".to_string(), 0)]);
        assert!(matches!(
            validate_flight_create(&base),
            Err(StoreError::Invalid(_))
        ));
    }
}
