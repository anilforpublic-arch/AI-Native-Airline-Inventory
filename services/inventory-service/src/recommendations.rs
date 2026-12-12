//! AI Recommendations — pure evaluation logic shared by both backends.
//!
//! Mirrors `flights.rs`: pure helpers for config resolution, guardrail checks,
//! snapshot construction, and the Level 2 decision. Store implementations only
//! do persistence under their existing lock/transaction discipline.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

use inventory_core::{CabinLedger, RecordType, WorldState};

use crate::store::{GuardrailRecord, StoreError, DEMO_FLIGHT_ID};

/// Request payload for submitting an AI recommendation (open door for the
/// future AI/ML service to emit recommendations into).
#[derive(Debug, Clone, Deserialize)]
pub struct RecommendationRequest {
    pub flight_id: Uuid,
    pub cabin: String,
    pub record_id: Uuid,
    pub delta: i32,
    pub model_version: Option<String>,
}

/// Status of a recommendation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecommendationStatus {
    Pending,
    AutoApplied,
    Approved,
    Rejected,
    RolledBack,
}

impl RecommendationStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            RecommendationStatus::Pending => "pending",
            RecommendationStatus::AutoApplied => "auto_applied",
            RecommendationStatus::Approved => "approved",
            RecommendationStatus::Rejected => "rejected",
            RecommendationStatus::RolledBack => "rolled_back",
        }
    }
}

/// Result of a single guardrail check.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardrailCheck {
    pub control: String,
    pub passed: bool,
    pub detail: String,
}

/// Snapshot of state for audit/rollback.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateSnapshot {
    pub flight_id: Uuid,
    pub cabin: String,
    pub record_id: Uuid,
    pub pool_record_id: Uuid,
    pub bucket_capacity: u32,
    pub pool_capacity: u32,
    pub cabin_total: u32,
    pub bucket_committed: u32,
    pub pool_committed: u32,
}

/// Full recommendation record as stored and returned by the API.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AIRecommendation {
    pub id: Uuid,
    pub scope: serde_json::Value,
    pub proposed_change: serde_json::Value,
    pub before_state: serde_json::Value,
    pub after_state: serde_json::Value,
    pub status: RecommendationStatus,
    pub guardrail_checks: Vec<GuardrailCheck>,
    pub model_version: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub applied_at: Option<DateTime<Utc>>,
    pub applied_by: Option<Uuid>,
}

/// Query parameters for listing recommendations.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RecommendationListQuery {
    pub cursor: Option<String>,
    pub limit: Option<i64>,
    pub status: Option<RecommendationStatus>,
}

/// Paginated list response.
#[derive(Debug, Clone, Serialize)]
pub struct AIRecommendationPage {
    pub items: Vec<AIRecommendation>,
    pub next_cursor: Option<String>,
}

/// Resolved guardrail config with its scope for circuit breaker counting.
#[derive(Debug, Clone)]
pub struct ResolvedConfig {
    pub config: GuardrailRecord,
    pub scope_type: String,
    pub scope_ref: Option<Uuid>,
}

/// Per-cabin bucket + pool snapshot for a specific bucket record.
#[derive(Debug, Clone)]
pub struct BucketSnapshot {
    pub bucket_record_id: Uuid,
    pub bucket_capacity: u32,
    pub bucket_committed: u32,
    pub pool_record_id: Uuid,
    pub pool_capacity: u32,
    pub pool_committed: u32,
    pub cabin_total: u32,
}

/// Result of evaluating all six controls.
#[derive(Debug, Clone)]
pub struct EvaluationResult {
    pub checks: Vec<GuardrailCheck>,
    pub floor_failed: bool,
    pub any_other_failed: bool,
    pub bucket_snapshot: BucketSnapshot,
}

const CONTROL_ORDER: [&str; 6] = [
    "capacity_cap",
    "floor_invariant",
    "rate_limit",
    "manual_lock",
    "audit_rollback",
    "circuit_breaker",
];

/// Resolve the most specific applicable guardrail config.
/// Precedence: bucket → cabin → flight → network.
pub fn resolve_guardrail_config(
    guardrails: &[GuardrailRecord],
    flight_id: Uuid,
    cabin: &str,
    record_id: Uuid,
) -> ResolvedConfig {
    // 1. Bucket scope (scope_type="bucket", scope_ref = record_id)
    if let Some(config) = guardrails
        .iter()
        .find(|g| g.scope_type == "bucket" && g.scope_ref == Some(record_id))
    {
        return ResolvedConfig {
            config: config.clone(),
            scope_type: "bucket".to_string(),
            scope_ref: Some(record_id),
        };
    }

    // 2. Cabin scope (scope_type="cabin", scope_ref = null) — applies to any cabin
    if let Some(config) = guardrails
        .iter()
        .find(|g| g.scope_type == "cabin" && g.scope_ref.is_none())
    {
        return ResolvedConfig {
            config: config.clone(),
            scope_type: "cabin".to_string(),
            scope_ref: None,
        };
    }

    // 3. Flight scope (scope_type="flight", scope_ref = flight_id)
    if let Some(config) = guardrails
        .iter()
        .find(|g| g.scope_type == "flight" && g.scope_ref == Some(flight_id))
    {
        return ResolvedConfig {
            config: config.clone(),
            scope_type: "flight".to_string(),
            scope_ref: Some(flight_id),
        };
    }

    // 4. Network scope (scope_type="network", scope_ref = null) — fallback
    if let Some(config) = guardrails
        .iter()
        .find(|g| g.scope_type == "network" && g.scope_ref.is_none())
    {
        return ResolvedConfig {
            config: config.clone(),
            scope_type: "network".to_string(),
            scope_ref: None,
        };
    }

    // 5. Default fallback (should never happen since both backends seed network)
    ResolvedConfig {
        config: crate::store::default_guardrails()[0].clone(),
        scope_type: "network".to_string(),
        scope_ref: None,
    }
}

/// Find the bucket record and its pool for a given flight/cabin/record_id.
pub fn find_bucket_and_pool(
    world: &WorldState,
    flight_id: Uuid,
    cabin: &str,
    record_id: Uuid,
) -> Result<BucketSnapshot, StoreError> {
    let flight = world
        .flight(&flight_id)
        .ok_or(StoreError::FlightNotFound(flight_id))?;

    let ledger = flight
        .cabins
        .get(cabin)
        .ok_or_else(|| StoreError::CabinNotFound {
            cabin: cabin.to_string(),
            flight_id,
        })?;

    // Find the target bucket record
    let bucket = ledger
        .records()
        .find(|r| r.id == record_id && r.record_type == RecordType::Bucket)
        .ok_or_else(|| {
            StoreError::Invalid(format!(
                "unknown bucket record {} for flight {} cabin {}",
                record_id, flight_id, cabin
            ))
        })?;

    let pool = &ledger.pool;

    let bucket_committed = bucket.state.blocked + bucket.state.holds + bucket.state.confirmed;
    let pool_committed = pool.state.blocked + pool.state.holds + pool.state.confirmed;

    Ok(BucketSnapshot {
        bucket_record_id: bucket.id,
        bucket_capacity: bucket.state.capacity,
        bucket_committed,
        pool_record_id: pool.id,
        pool_capacity: pool.state.capacity,
        pool_committed,
        cabin_total: ledger.cabin_total,
    })
}

/// Check control 1: capacity cap.
/// Fails when |delta| * 100 > capacity_cap_pct * cabin_total.
/// Full bucket closure (delta == -bucket_capacity) always fails.
fn check_capacity_cap(
    config: &GuardrailRecord,
    delta: i32,
    snapshot: &BucketSnapshot,
) -> GuardrailCheck {
    // Full bucket closure always fails the cap
    if delta < 0 && (-delta) as u32 == snapshot.bucket_capacity && snapshot.bucket_capacity > 0 {
        return GuardrailCheck {
            control: "capacity_cap".to_string(),
            passed: false,
            detail: format!(
                "full bucket closure (delta={}, bucket_capacity={}) exceeds cap",
                delta, snapshot.bucket_capacity
            ),
        };
    }

    let abs_delta = delta.unsigned_abs() as u64;
    let cap_pct = config.capacity_cap_pct as u64;
    let cabin_total = snapshot.cabin_total as u64;

    // Cross-multiply to avoid floating point: |delta| * 100 > cap_pct * cabin_total
    let exceeds = abs_delta * 100 > cap_pct * cabin_total;

    GuardrailCheck {
        control: "capacity_cap".to_string(),
        passed: !exceeds,
        detail: format!(
            "delta={}, cap_pct={}, cabin_total={}, exceeds={}",
            delta, cap_pct, cabin_total, exceeds
        ),
    }
}

/// Check control 2: floor invariant.
/// Fails when bucket_capacity + delta < bucket_committed OR pool_capacity - delta < pool_committed.
fn check_floor_invariant(delta: i32, snapshot: &BucketSnapshot) -> GuardrailCheck {
    let new_bucket_capacity = snapshot.bucket_capacity as i64 + delta as i64;
    let new_pool_capacity = snapshot.pool_capacity as i64 - delta as i64;

    let bucket_fails = new_bucket_capacity < snapshot.bucket_committed as i64;
    let pool_fails = new_pool_capacity < snapshot.pool_committed as i64;

    let fails = bucket_fails || pool_fails;

    let detail = if bucket_fails {
        format!(
            "bucket capacity would be {} (< committed {})",
            new_bucket_capacity, snapshot.bucket_committed
        )
    } else if pool_fails {
        format!(
            "pool capacity would be {} (< committed {})",
            new_pool_capacity, snapshot.pool_committed
        )
    } else {
        format!(
            "bucket {}->{} pool {}->{}, both >= committed",
            snapshot.bucket_capacity,
            new_bucket_capacity,
            snapshot.pool_capacity,
            new_pool_capacity
        )
    };

    GuardrailCheck {
        control: "floor_invariant".to_string(),
        passed: !fails,
        detail,
    }
}

/// Check control 3: rate limit.
/// Fails when the most recent auto_applied recommendation for the same flight
/// has applied_at within rate_limit_minutes before now.
/// rate_limit_minutes = 0 never defers.
/// Only auto_applied rows count.
fn check_rate_limit(
    config: &GuardrailRecord,
    recent_auto_applied: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> GuardrailCheck {
    if config.rate_limit_minutes == 0 {
        return GuardrailCheck {
            control: "rate_limit".to_string(),
            passed: true,
            detail: "rate_limit_minutes=0 (no limit)".to_string(),
        };
    }

    let limit_minutes = config.rate_limit_minutes as i64;
    let cutoff = now - Duration::minutes(limit_minutes);

    let fails = recent_auto_applied.map_or(false, |last| last > cutoff);

    let minutes_since = recent_auto_applied.map(|last| (now - last).num_minutes());

    let detail = match minutes_since {
        Some(m) => format!(
            "minutes_since_last_auto_apply={}, limit_minutes={}, exceeded={}",
            m, limit_minutes, fails
        ),
        None => format!(
            "no prior auto_apply, limit_minutes={}, passed",
            limit_minutes
        ),
    };

    GuardrailCheck {
        control: "rate_limit".to_string(),
        passed: !fails,
        detail,
    }
}

/// Check control 4: manual lock.
/// Fails when lock_state = "locked".
fn check_manual_lock(config: &GuardrailRecord) -> GuardrailCheck {
    let locked = config.lock_state == "locked";

    GuardrailCheck {
        control: "manual_lock".to_string(),
        passed: !locked,
        detail: format!(
            "lock_state={}, scope_type={}",
            config.lock_state, config.scope_type
        ),
    }
}

/// Check control 5: audit + rollback.
/// Always passes once snapshots are recorded.
fn check_audit_rollback() -> GuardrailCheck {
    GuardrailCheck {
        control: "audit_rollback".to_string(),
        passed: true,
        detail: "before_state captured at evaluation".to_string(),
    }
}

/// Check control 6: circuit breaker.
/// Counts auto_applied recommendations in the trailing hour scoped to the
/// resolved config. Fails when count >= max_auto_changes_per_hour.
/// max_auto_changes_per_hour absent/non-integer/non-positive disables the breaker.
fn check_circuit_breaker(config: &GuardrailRecord, trailing_hour_count: u32) -> GuardrailCheck {
    let threshold = config
        .circuit_breaker_threshold
        .get("max_auto_changes_per_hour")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    // Disabled if not a positive integer
    if threshold == 0 {
        return GuardrailCheck {
            control: "circuit_breaker".to_string(),
            passed: true,
            detail: "circuit breaker disabled (threshold=0)".to_string(),
        };
    }

    let fails = trailing_hour_count >= threshold as u32;

    GuardrailCheck {
        control: "circuit_breaker".to_string(),
        passed: !fails,
        detail: format!(
            "trailing_hour_auto_applies={}, threshold={}, exceeded={}",
            trailing_hour_count, threshold, fails
        ),
    }
}

/// Evaluate all six controls.
pub fn evaluate_all_controls(
    guardrails: &[GuardrailRecord],
    flight_id: Uuid,
    cabin: &str,
    record_id: Uuid,
    delta: i32,
    recent_auto_applied: Option<DateTime<Utc>>,
    trailing_hour_auto_applied_count: u32,
    now: DateTime<Utc>,
    world: &WorldState,
) -> Result<EvaluationResult, StoreError> {
    let resolved = resolve_guardrail_config(guardrails, flight_id, cabin, record_id);
    let snapshot = find_bucket_and_pool(world, flight_id, cabin, record_id)?;

    let cap_check = check_capacity_cap(&resolved.config, delta, &snapshot);
    let floor_check = check_floor_invariant(delta, &snapshot);
    let rate_check = check_rate_limit(&resolved.config, recent_auto_applied, now);
    let lock_check = check_manual_lock(&resolved.config);
    let audit_check = check_audit_rollback();
    let circuit_check = check_circuit_breaker(&resolved.config, trailing_hour_auto_applied_count);

    let checks = vec![
        cap_check,
        floor_check,
        rate_check,
        lock_check,
        audit_check,
        circuit_check,
    ];

    let floor_failed = !checks[1].passed; // floor_invariant is index 1
    let any_other_failed = checks.iter().enumerate().any(|(i, c)| i != 1 && !c.passed);

    Ok(EvaluationResult {
        checks,
        floor_failed,
        any_other_failed,
        bucket_snapshot: snapshot,
    })
}

/// Build the scope JSON for storage.
pub fn build_scope(flight_id: Uuid, cabin: &str, record_id: Uuid) -> serde_json::Value {
    serde_json::json!({
        "scope_type": "bucket",
        "flight_id": flight_id,
        "cabin": cabin,
        "record_id": record_id,
    })
}

/// Build the proposed_change JSON for storage.
pub fn build_proposed_change(record_id: Uuid, delta: i32) -> serde_json::Value {
    serde_json::json!({
        "record_id": record_id,
        "delta": delta,
    })
}

/// Build the before_state JSON snapshot.
pub fn build_before_state(
    snapshot: &BucketSnapshot,
    flight_id: Uuid,
    cabin: &str,
) -> serde_json::Value {
    serde_json::json!({
        "flight_id": flight_id,
        "cabin": cabin,
        "record_id": snapshot.bucket_record_id,
        "pool_record_id": snapshot.pool_record_id,
        "bucket_capacity": snapshot.bucket_capacity,
        "pool_capacity": snapshot.pool_capacity,
        "cabin_total": snapshot.cabin_total,
        "bucket_committed": snapshot.bucket_committed,
        "pool_committed": snapshot.pool_committed,
    })
}

/// Build the after_state JSON snapshot (same shape as before_state).
pub fn build_after_state(
    bucket_capacity: u32,
    pool_capacity: u32,
    bucket_committed: u32,
    pool_committed: u32,
    snapshot: &BucketSnapshot,
    flight_id: Uuid,
    cabin: &str,
) -> serde_json::Value {
    serde_json::json!({
        "flight_id": flight_id,
        "cabin": cabin,
        "record_id": snapshot.bucket_record_id,
        "pool_record_id": snapshot.pool_record_id,
        "bucket_capacity": bucket_capacity,
        "pool_capacity": pool_capacity,
        "cabin_total": snapshot.cabin_total,
        "bucket_committed": bucket_committed,
        "pool_committed": pool_committed,
    })
}

/// Apply the capacity change to the WorldState (bucket + pool).
pub fn apply_capacity_change(
    world: &mut WorldState,
    flight_id: Uuid,
    cabin: &str,
    record_id: Uuid,
    delta: i32,
) -> Result<(u32, u32), StoreError> {
    let flight = world
        .flight_mut(&flight_id)
        .ok_or(StoreError::FlightNotFound(flight_id))?;

    let ledger = flight
        .cabins
        .get_mut(cabin)
        .ok_or_else(|| StoreError::CabinNotFound {
            cabin: cabin.to_string(),
            flight_id,
        })?;

    // Find and update the bucket
    let bucket = ledger.find_mut(record_id).ok_or_else(|| {
        StoreError::Invalid(format!(
            "bucket record {} not found for flight {} cabin {}",
            record_id, flight_id, cabin
        ))
    })?;

    // Verify it's a bucket, not pool
    if bucket.record_type != RecordType::Bucket {
        return Err(StoreError::Invalid(
            "target record must be a bucket, not pool".to_string(),
        ));
    }

    let new_bucket_capacity = (bucket.state.capacity as i64 + delta as i64) as u32;
    bucket.state.capacity = new_bucket_capacity;
    bucket.state.version += 1;

    // Update the pool (absorbs -delta)
    let new_pool_capacity = (ledger.pool.state.capacity as i64 - delta as i64) as u32;
    ledger.pool.state.capacity = new_pool_capacity;
    ledger.pool.state.version += 1;

    // Update cabin_total (should remain unchanged, but keep consistent)
    let bucket_sum: u32 = ledger.buckets.iter().map(|b| b.state.capacity).sum();
    ledger.cabin_total = bucket_sum + new_pool_capacity;

    Ok((new_bucket_capacity, new_pool_capacity))
}

/// Reverse the capacity change (for rollback).
pub fn rollback_capacity_change(
    world: &mut WorldState,
    flight_id: Uuid,
    cabin: &str,
    record_id: Uuid,
    before_bucket_capacity: u32,
    before_pool_capacity: u32,
) -> Result<(), StoreError> {
    let flight = world
        .flight_mut(&flight_id)
        .ok_or(StoreError::FlightNotFound(flight_id))?;

    let ledger = flight
        .cabins
        .get_mut(cabin)
        .ok_or_else(|| StoreError::CabinNotFound {
            cabin: cabin.to_string(),
            flight_id,
        })?;

    // Restore bucket
    let bucket = ledger.find_mut(record_id).ok_or_else(|| {
        StoreError::Invalid(format!(
            "bucket record {} not found for flight {} cabin {}",
            record_id, flight_id, cabin
        ))
    })?;

    // Verify it's a bucket, not pool
    if bucket.record_type != RecordType::Bucket {
        return Err(StoreError::Invalid(
            "target record must be a bucket, not pool".to_string(),
        ));
    }

    bucket.state.capacity = before_bucket_capacity;
    bucket.state.version += 1;

    // Restore pool
    ledger.pool.state.capacity = before_pool_capacity;
    ledger.pool.state.version += 1;

    // Update cabin_total
    let bucket_sum: u32 = ledger.buckets.iter().map(|b| b.state.capacity).sum();
    ledger.cabin_total = bucket_sum + before_pool_capacity;

    Ok(())
}

/// Check if floor holds for current committed seats (for approve/rollback re-check).
pub fn check_floor_at_apply(
    world: &WorldState,
    flight_id: Uuid,
    cabin: &str,
    record_id: Uuid,
    new_bucket_capacity: u32,
    new_pool_capacity: u32,
) -> Result<bool, StoreError> {
    let flight = world
        .flight(&flight_id)
        .ok_or(StoreError::FlightNotFound(flight_id))?;

    let ledger = flight
        .cabins
        .get(cabin)
        .ok_or_else(|| StoreError::CabinNotFound {
            cabin: cabin.to_string(),
            flight_id,
        })?;

    // Find the bucket
    let bucket = ledger
        .records()
        .find(|r| r.id == record_id && r.record_type == RecordType::Bucket)
        .ok_or_else(|| {
            StoreError::Invalid(format!(
                "bucket record {} not found for flight {} cabin {}",
                record_id, flight_id, cabin
            ))
        })?;

    let bucket_committed = bucket.state.blocked + bucket.state.holds + bucket.state.confirmed;
    let pool_committed =
        ledger.pool.state.blocked + ledger.pool.state.holds + ledger.pool.state.confirmed;

    Ok(new_bucket_capacity >= bucket_committed && new_pool_capacity >= pool_committed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use inventory_core::WorldState;

    fn demo_guardrails() -> Vec<GuardrailRecord> {
        crate::store::default_guardrails()
    }

    fn setup_world() -> WorldState {
        let mut world = WorldState::new();
        let totals = crate::store::demo_cabin_totals();
        let raw_specs = crate::store::demo_bucket_specs();
        let flight_id = DEMO_FLIGHT_ID;

        let mut seed_map: BTreeMap<String, (u32, Vec<inventory_core::RecordSeed>)> =
            BTreeMap::new();
        for (cabin, entries) in &raw_specs {
            let cabin_idx: u8 = match cabin.as_str() {
                "Y" => 1,
                "W" => 2,
                "C" => 3,
                _ => 0,
            };
            let seeds: Vec<inventory_core::RecordSeed> = entries
                .iter()
                .map(
                    |(combination, capacity, record_idx)| inventory_core::RecordSeed {
                        id: crate::store::seed_record_id(0x0101, cabin_idx, *record_idx),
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
                    },
                )
                .collect();
            seed_map.insert(cabin.clone(), (totals[cabin], seeds));
        }
        world.add_flight_from_seeds(flight_id, seed_map).unwrap();
        world
    }

    #[test]
    fn config_precedence_bucket_over_flight_over_network() {
        let mut guardrails = demo_guardrails();
        // Add flight config with higher cap
        guardrails.push(GuardrailRecord {
            id: Some(Uuid::new_v4()),
            scope_type: "flight".to_string(),
            scope_ref: Some(DEMO_FLIGHT_ID),
            capacity_cap_pct: 50,
            rate_limit_minutes: 30,
            lock_state: "unlocked".to_string(),
            locked_by: None,
            circuit_breaker_threshold: serde_json::json!({"max_auto_changes_per_hour": 6}),
        });
        // Add bucket config with lower cap
        let value_bucket_id = crate::store::seed_record_id(0x0101, 1, 1); // Y value bucket
        guardrails.push(GuardrailRecord {
            id: Some(Uuid::new_v4()),
            scope_type: "bucket".to_string(),
            scope_ref: Some(value_bucket_id),
            capacity_cap_pct: 5,
            rate_limit_minutes: 30,
            lock_state: "unlocked".to_string(),
            locked_by: None,
            circuit_breaker_threshold: serde_json::json!({"max_auto_changes_per_hour": 6}),
        });

        // Bucket config should win for the value bucket
        let resolved = resolve_guardrail_config(&guardrails, DEMO_FLIGHT_ID, "Y", value_bucket_id);
        assert_eq!(resolved.scope_type, "bucket");
        assert_eq!(resolved.config.capacity_cap_pct, 5);

        // Flight config should win for the flex bucket (no bucket config)
        let flex_bucket_id = crate::store::seed_record_id(0x0101, 1, 2); // Y flex bucket
        let resolved = resolve_guardrail_config(&guardrails, DEMO_FLIGHT_ID, "Y", flex_bucket_id);
        assert_eq!(resolved.scope_type, "flight");
        assert_eq!(resolved.config.capacity_cap_pct, 50);

        // Flight config applies to all cabins of this flight, including W
        let w_bucket_id = crate::store::seed_record_id(0x0101, 2, 1); // W bucket
        let resolved = resolve_guardrail_config(&guardrails, DEMO_FLIGHT_ID, "W", w_bucket_id);
        assert_eq!(resolved.scope_type, "flight");
        assert_eq!(resolved.config.capacity_cap_pct, 50);
    }

    #[test]
    fn capacity_cap_boundary_exactly_at_cap_passes() {
        let guardrails = demo_guardrails(); // 15% cap, Y cabin_total = 176
        let world = setup_world();
        let value_bucket_id = crate::store::seed_record_id(0x0101, 1, 1);
        let snapshot = find_bucket_and_pool(&world, DEMO_FLIGHT_ID, "Y", value_bucket_id).unwrap();

        // 15% of 176 = 26.4, so max delta = 26 (26*100 = 2600 <= 15*176 = 2640)
        // delta = 27 would be 2700 > 2640, fails
        let check = check_capacity_cap(&guardrails[0], 26, &snapshot);
        assert!(check.passed, "delta=26 should pass (exactly at cap)");

        let check = check_capacity_cap(&guardrails[0], 27, &snapshot);
        assert!(!check.passed, "delta=27 should fail (exceeds cap)");
    }

    #[test]
    fn full_bucket_closure_always_fails_cap() {
        let guardrails = demo_guardrails();
        let world = setup_world();
        let value_bucket_id = crate::store::seed_record_id(0x0101, 1, 1);
        let snapshot = find_bucket_and_pool(&world, DEMO_FLIGHT_ID, "Y", value_bucket_id).unwrap();

        // Full closure: delta = -bucket_capacity
        let check = check_capacity_cap(
            &guardrails[0],
            -(snapshot.bucket_capacity as i32),
            &snapshot,
        );
        assert!(!check.passed, "full bucket closure should always fail cap");
        assert!(check.detail.contains("full bucket closure"));
    }

    #[test]
    fn floor_invariant_rejects_shrink_below_committed() {
        let world = setup_world();
        let value_bucket_id = crate::store::seed_record_id(0x0101, 1, 1);
        let snapshot = find_bucket_and_pool(&world, DEMO_FLIGHT_ID, "Y", value_bucket_id).unwrap();

        // No committed seats initially, so delta -5 should pass floor
        let check = check_floor_invariant(-5, &snapshot);
        assert!(check.passed);

        // Manually add committed seats to the bucket (simulate holds/confirmed)
        // We can't easily mutate the world in a pure test, so test the logic directly:
        // If bucket_committed = 10, bucket_capacity = 70, delta = -61 -> new capacity = 9 < 10 fails
        let mut snapshot_with_committed = snapshot.clone();
        snapshot_with_committed.bucket_committed = 10;
        let check = check_floor_invariant(-61, &snapshot_with_committed);
        assert!(!check.passed);
        assert!(check.detail.contains("bucket capacity would be 9"));
    }

    #[test]
    fn floor_invariant_rejects_pool_overflow() {
        let world = setup_world();
        let value_bucket_id = crate::store::seed_record_id(0x0101, 1, 1);
        let mut snapshot =
            find_bucket_and_pool(&world, DEMO_FLIGHT_ID, "Y", value_bucket_id).unwrap();

        // Pool committed = 50, pool_capacity = 54, delta = +10 -> new pool = 44 < 50 fails
        snapshot.pool_committed = 50;
        let check = check_floor_invariant(10, &snapshot);
        assert!(!check.passed);
        assert!(check.detail.contains("pool capacity would be 44"));
    }

    #[test]
    fn rate_limit_zero_never_defers() {
        let mut config = demo_guardrails()[0].clone();
        config.rate_limit_minutes = 0;
        let now = Utc::now();
        let recent = Some(now - Duration::minutes(5)); // very recent

        let check = check_rate_limit(&config, recent, now);
        assert!(check.passed);
        assert!(check.detail.contains("rate_limit_minutes=0"));
    }

    #[test]
    fn rate_limit_respects_boundary() {
        let mut config = demo_guardrails()[0].clone();
        config.rate_limit_minutes = 30;
        let now = Utc::now();

        // Exactly at boundary (30 minutes ago) -> passes
        let recent = Some(now - Duration::minutes(30));
        let check = check_rate_limit(&config, recent, now);
        assert!(check.passed);

        // Just within boundary (29 minutes ago) -> fails
        let recent = Some(now - Duration::minutes(29));
        let check = check_rate_limit(&config, recent, now);
        assert!(!check.passed);
    }

    #[test]
    fn manual_lock_blocks() {
        let mut config = demo_guardrails()[0].clone();
        config.lock_state = "locked".to_string();

        let check = check_manual_lock(&config);
        assert!(!check.passed);
        assert!(check.detail.contains("lock_state=locked"));
    }

    #[test]
    fn circuit_breaker_disabled_when_threshold_zero() {
        let mut config = demo_guardrails()[0].clone();
        config.circuit_breaker_threshold = serde_json::json!({"max_auto_changes_per_hour": 0});

        let check = check_circuit_breaker(&config, 100);
        assert!(check.passed);
        assert!(check.detail.contains("disabled"));
    }

    #[test]
    fn circuit_breaker_counts_correctly() {
        let mut config = demo_guardrails()[0].clone();
        config.circuit_breaker_threshold = serde_json::json!({"max_auto_changes_per_hour": 6});

        // 5 in trailing hour -> passes (6th would be allowed)
        let check = check_circuit_breaker(&config, 5);
        assert!(check.passed);

        // 6 in trailing hour -> fails (7th would be blocked)
        let check = check_circuit_breaker(&config, 6);
        assert!(!check.passed);

        // 7 in trailing hour -> fails
        let check = check_circuit_breaker(&config, 7);
        assert!(!check.passed);
    }

    #[test]
    fn evaluate_all_controls_records_six_checks() {
        let guardrails = demo_guardrails();
        let world = setup_world();
        let value_bucket_id = crate::store::seed_record_id(0x0101, 1, 1);

        let result = evaluate_all_controls(
            &guardrails,
            DEMO_FLIGHT_ID,
            "Y",
            value_bucket_id,
            10,
            None,
            0,
            Utc::now(),
            &world,
        )
        .unwrap();

        assert_eq!(result.checks.len(), 6);
        for (i, expected_control) in CONTROL_ORDER.iter().enumerate() {
            assert_eq!(result.checks[i].control, *expected_control);
        }
    }

    #[test]
    fn apply_capacity_change_preserves_cabin_total() {
        let mut world = setup_world();
        let value_bucket_id = crate::store::seed_record_id(0x0101, 1, 1);

        let cabin_total_before = {
            let flight = world.flight(&DEMO_FLIGHT_ID).unwrap();
            flight.cabins.get("Y").unwrap().cabin_total
        };

        let (new_bucket, new_pool) =
            apply_capacity_change(&mut world, DEMO_FLIGHT_ID, "Y", value_bucket_id, 10).unwrap();

        let flight = world.flight(&DEMO_FLIGHT_ID).unwrap();
        let cabin_total_after = flight.cabins.get("Y").unwrap().cabin_total;

        assert_eq!(cabin_total_before, cabin_total_after);
        assert_eq!(new_bucket, 80); // 70 + 10
        assert_eq!(new_pool, 44); // 54 - 10
    }

    #[test]
    fn rollback_restores_exact_state() {
        let mut world = setup_world();
        let value_bucket_id = crate::store::seed_record_id(0x0101, 1, 1);

        // Capture before state
        let before_bucket = {
            let flight = world.flight(&DEMO_FLIGHT_ID).unwrap();
            flight
                .cabins
                .get("Y")
                .unwrap()
                .buckets
                .iter()
                .find(|b| b.id == value_bucket_id)
                .unwrap()
                .state
                .capacity
        };
        let before_pool = {
            let flight = world.flight(&DEMO_FLIGHT_ID).unwrap();
            flight.cabins.get("Y").unwrap().pool.state.capacity
        };

        // Apply change
        apply_capacity_change(&mut world, DEMO_FLIGHT_ID, "Y", value_bucket_id, 10).unwrap();

        // Rollback
        rollback_capacity_change(
            &mut world,
            DEMO_FLIGHT_ID,
            "Y",
            value_bucket_id,
            before_bucket,
            before_pool,
        )
        .unwrap();

        // Verify restored
        let after_bucket = {
            let flight = world.flight(&DEMO_FLIGHT_ID).unwrap();
            flight
                .cabins
                .get("Y")
                .unwrap()
                .buckets
                .iter()
                .find(|b| b.id == value_bucket_id)
                .unwrap()
                .state
                .capacity
        };
        let after_pool = {
            let flight = world.flight(&DEMO_FLIGHT_ID).unwrap();
            flight.cabins.get("Y").unwrap().pool.state.capacity
        };

        assert_eq!(after_bucket, before_bucket);
        assert_eq!(after_pool, before_pool);
    }
}
