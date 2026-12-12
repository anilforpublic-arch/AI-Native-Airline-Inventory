use chrono::{TimeZone, Utc};
use inventory_core::*;
use serde_json::json;
use std::collections::BTreeMap;
use uuid::Uuid;

fn cabin_totals(pairs: &[(&str, u32)]) -> BTreeMap<Cabin, u32> {
    pairs.iter().map(|(c, t)| (c.to_string(), *t)).collect()
}

fn bucket_specs(
    cabin: &str,
    specs: Vec<(AttributeCombination, u32)>,
) -> BTreeMap<Cabin, Vec<(AttributeCombination, u32)>> {
    let mut m = BTreeMap::new();
    m.insert(cabin.to_string(), specs);
    m
}

fn sample_flight() -> (Uuid, FlightInventory) {
    let fid = Uuid::new_v4();
    let totals = cabin_totals(&[("Y", 100), ("C", 10)]);
    let specs: BTreeMap<Cabin, Vec<(AttributeCombination, u32)>> = {
        let mut m = BTreeMap::new();
        m.insert(
            "Y".to_string(),
            vec![
                (
                    AttributeCombination::new(&[
                        ("refundable", json!(true)),
                        ("fare_type", json!("flex")),
                    ]),
                    40,
                ),
                (
                    AttributeCombination::new(&[("refundable", json!(true))]),
                    20,
                ),
            ],
        );
        m.insert(
            "C".to_string(),
            vec![(AttributeCombination::new(&[("refundable", json!(true))]), 4)],
        );
        m
    };
    let flight = FlightInventory::new(fid, &totals, &specs).unwrap();
    (fid, flight)
}

fn world_with_flight() -> (WorldState, Uuid) {
    let mut world = WorldState::new();
    let (fid, flight) = sample_flight();
    world.add_flight(flight).unwrap();
    (world, fid)
}

fn leg(flight_id: Uuid, cabin: &str, seats: u32, combo: AttributeCombination) -> LegRequest {
    LegRequest {
        flight_id,
        cabin: cabin.to_string(),
        combination: combo,
        seats,
    }
}

fn empty_combo() -> AttributeCombination {
    AttributeCombination::default()
}

fn flex_combo() -> AttributeCombination {
    AttributeCombination::new(&[("refundable", json!(true)), ("fare_type", json!("flex"))])
}

fn refundable_combo() -> AttributeCombination {
    AttributeCombination::new(&[("refundable", json!(true))])
}

/// A demand whose value is the *string* `"true"` — must never match the
/// boolean `true` stored on buckets (typed-value strictness, N3b).
fn string_refundable_combo() -> AttributeCombination {
    AttributeCombination::new(&[("refundable", json!("true"))])
}

fn sellable(world: &WorldState, fid: Uuid, cabin: &str) -> u32 {
    world
        .flight(&fid)
        .unwrap()
        .cabins
        .get(cabin)
        .unwrap()
        .records()
        .map(|r| r.state.sellable())
        .sum()
}

fn record_with(
    world: &WorldState,
    fid: Uuid,
    cabin: &str,
    predicate: impl Fn(&InventoryRecord) -> bool,
) -> InventoryRecord {
    world
        .flight(&fid)
        .unwrap()
        .cabins
        .get(cabin)
        .unwrap()
        .records()
        .find(|r| predicate(r))
        .cloned()
        .unwrap()
}

#[test]
fn capacity_invariant_rejects_bucket_overflow() {
    let totals = cabin_totals(&[("Y", 10)]);
    let specs = bucket_specs("Y", vec![(empty_combo(), 7), (empty_combo(), 6)]);
    let err = FlightInventory::new(Uuid::new_v4(), &totals, &specs).unwrap_err();
    assert_eq!(
        err,
        InventoryError::CapacityInvariant { sum: 13, total: 10 }
    );
}

#[test]
fn pool_gets_remainder_and_capacities_sum_to_cabin_total() {
    let (world, fid) = world_with_flight();
    let ledger = world.flight(&fid).unwrap().cabins.get("Y").unwrap();
    assert_eq!(ledger.capacity_sum(), 100);
    assert_eq!(ledger.pool.state.capacity, 40);
    world.check_invariants().unwrap();
}

/// D5 hierarchy (Q26=A): a demand matches a bucket only when the bucket's
/// combination covers ALL of the demand's attributes. A flex demand
/// `{refundable:true, fare_type:flex}` is NOT covered by the less-specific
/// `{refundable:true}` bucket, so it draws from the flex bucket first and the
/// pool second — the intermediate bucket is skipped entirely.
#[test]
fn flex_demand_skips_less_specific_bucket_and_draws_flex_then_pool() {
    let (mut world, fid) = world_with_flight();
    let plans = world.sell_legs(&[leg(fid, "Y", 45, flex_combo())]).unwrap();
    assert_eq!(plans.len(), 1);
    let flex = record_with(&world, fid, "Y", |r| {
        r.record_type == RecordType::Bucket && r.combination.as_ref().unwrap().specificity() == 2
    });
    let refundable = record_with(&world, fid, "Y", |r| {
        r.record_type == RecordType::Bucket && r.combination.as_ref().unwrap().specificity() == 1
    });
    let pool = world
        .flight(&fid)
        .unwrap()
        .cabins
        .get("Y")
        .unwrap()
        .pool
        .clone();
    assert_eq!(flex.state.confirmed, 40);
    assert_eq!(
        refundable.state.confirmed, 0,
        "less-specific bucket must not serve a more specific demand"
    );
    assert_eq!(pool.state.confirmed, 5);
    world.check_invariants().unwrap();
}

/// D5 hierarchy: a `{refundable:true}` demand is covered by BOTH buckets, so
/// the most-specific (flex, specificity 2) bucket drains first, then the
/// less-specific bucket, then the pool.
#[test]
fn refundable_demand_drains_most_specific_covering_bucket_first() {
    let (mut world, fid) = world_with_flight();
    world
        .sell_legs(&[leg(fid, "Y", 30, refundable_combo())])
        .unwrap();
    let flex = record_with(&world, fid, "Y", |r| {
        r.record_type == RecordType::Bucket && r.combination.as_ref().unwrap().specificity() == 2
    });
    let refundable = record_with(&world, fid, "Y", |r| {
        r.record_type == RecordType::Bucket && r.combination.as_ref().unwrap().specificity() == 1
    });
    assert_eq!(
        flex.state.confirmed, 30,
        "most-specific covering bucket drains first"
    );
    assert_eq!(refundable.state.confirmed, 0);

    // 15 more: 10 remaining in the flex bucket, then 5 from the refundable bucket.
    world
        .sell_legs(&[leg(fid, "Y", 15, refundable_combo())])
        .unwrap();
    let flex = record_with(&world, fid, "Y", |r| {
        r.record_type == RecordType::Bucket && r.combination.as_ref().unwrap().specificity() == 2
    });
    let refundable = record_with(&world, fid, "Y", |r| {
        r.record_type == RecordType::Bucket && r.combination.as_ref().unwrap().specificity() == 1
    });
    assert_eq!(flex.state.confirmed, 40);
    assert_eq!(refundable.state.confirmed, 5);
    world.check_invariants().unwrap();
}

/// Typed-value strictness (N3b): the string `"true"` never matches the
/// boolean `true` on buckets, so such a demand finds no covering bucket and
/// falls through to the pool only.
#[test]
fn string_typed_value_does_not_match_boolean_value() {
    let (mut world, fid) = world_with_flight();
    world
        .sell_legs(&[leg(fid, "Y", 6, string_refundable_combo())])
        .unwrap();
    let pool = world
        .flight(&fid)
        .unwrap()
        .cabins
        .get("Y")
        .unwrap()
        .pool
        .clone();
    assert_eq!(
        pool.state.confirmed, 6,
        "no bucket covers a string-typed demand; pool serves it"
    );
    let flex = record_with(&world, fid, "Y", |r| {
        r.record_type == RecordType::Bucket && r.combination.as_ref().unwrap().specificity() == 2
    });
    let refundable = record_with(&world, fid, "Y", |r| {
        r.record_type == RecordType::Bucket && r.combination.as_ref().unwrap().specificity() == 1
    });
    assert_eq!(flex.state.confirmed, 0);
    assert_eq!(refundable.state.confirmed, 0);
    world.check_invariants().unwrap();
}

#[test]
fn oversell_rejected_and_state_unchanged() {
    let (mut world, fid) = world_with_flight();
    // A flex demand is covered only by the flex bucket (40) + pool (40) = 80.
    let err = world
        .sell_legs(&[leg(fid, "Y", 141, flex_combo())])
        .unwrap_err();
    assert!(matches!(
        err,
        InventoryError::InsufficientAvailability {
            requested: 141,
            available: 80,
            ..
        }
    ));
    assert_eq!(sellable(&world, fid, "Y"), 100);
    world.check_invariants().unwrap();
}

/// D5 hierarchy: an empty-attribute demand is covered by every bucket, so it
/// drains the buckets in specificity order (flex 40, then refundable 20) and
/// only then touches the pool.
#[test]
fn unrestricted_demand_drains_buckets_in_specificity_order_then_pool() {
    let (mut world, fid) = world_with_flight();
    world
        .sell_legs(&[leg(fid, "Y", 41, empty_combo())])
        .unwrap();
    let flex = record_with(&world, fid, "Y", |r| {
        r.record_type == RecordType::Bucket && r.combination.as_ref().unwrap().specificity() == 2
    });
    let refundable = record_with(&world, fid, "Y", |r| {
        r.record_type == RecordType::Bucket && r.combination.as_ref().unwrap().specificity() == 1
    });
    let pool = world
        .flight(&fid)
        .unwrap()
        .cabins
        .get("Y")
        .unwrap()
        .pool
        .clone();
    assert_eq!(flex.state.confirmed, 40);
    assert_eq!(refundable.state.confirmed, 1);
    assert_eq!(
        pool.state.confirmed, 0,
        "pool is the last resort, not the first"
    );

    // Drain the rest: 19 remaining refundable bucket + 40 pool = 59.
    world
        .sell_legs(&[leg(fid, "Y", 59, empty_combo())])
        .unwrap();
    let refundable = record_with(&world, fid, "Y", |r| {
        r.record_type == RecordType::Bucket && r.combination.as_ref().unwrap().specificity() == 1
    });
    let pool = world
        .flight(&fid)
        .unwrap()
        .cabins
        .get("Y")
        .unwrap()
        .pool
        .clone();
    assert_eq!(refundable.state.confirmed, 20);
    assert_eq!(pool.state.confirmed, 40);
    assert_eq!(sellable(&world, fid, "Y"), 0);
    world.check_invariants().unwrap();
}

#[test]
fn commit_detects_state_changed_between_plan_and_commit() {
    let (mut world, fid) = world_with_flight();
    // Flex demand: 80 sellable (flex bucket 40 + pool 40).
    let plans = world.plan_sell(&[leg(fid, "Y", 80, flex_combo())]).unwrap();
    world.sell_legs(&[leg(fid, "Y", 80, flex_combo())]).unwrap();
    let err = world.commit_sell(plans).unwrap_err();
    assert!(matches!(
        err,
        InventoryError::InsufficientAvailability { .. }
    ));
    // Only the refundable bucket (20) remains sellable.
    assert_eq!(sellable(&world, fid, "Y"), 20);
}

#[test]
fn hold_confirm_release_cycle() {
    let (mut world, fid) = world_with_flight();
    let now = Utc.with_ymd_and_hms(2027, 1, 1, 12, 0, 0).unwrap();
    let plan = world.plan_hold(&[leg(fid, "Y", 5, flex_combo())]).unwrap();
    let hold = world.commit_hold(plan, 5, now, 20, None).unwrap();
    assert_eq!(hold.status, HoldStatus::Active);
    assert_eq!(sellable(&world, fid, "Y"), 95);
    world.check_invariants().unwrap();

    let confirmed = world.confirm_hold(hold.id).unwrap();
    assert_eq!(confirmed.status, HoldStatus::Confirmed);
    assert_eq!(sellable(&world, fid, "Y"), 95);
    world.check_invariants().unwrap();

    let err = world.release_hold(hold.id).unwrap_err();
    assert!(matches!(err, InventoryError::HoldNotActive { .. }));
}

#[test]
fn hold_release_returns_seats() {
    let (mut world, fid) = world_with_flight();
    let now = Utc.with_ymd_and_hms(2027, 1, 1, 12, 0, 0).unwrap();
    let plan = world.plan_hold(&[leg(fid, "Y", 5, flex_combo())]).unwrap();
    let hold = world.commit_hold(plan, 5, now, 20, None).unwrap();
    let released = world.release_hold(hold.id).unwrap();
    assert_eq!(released.status, HoldStatus::Released);
    assert_eq!(sellable(&world, fid, "Y"), 100);
    world.check_invariants().unwrap();
}

#[test]
fn hold_expiry_releases_seats() {
    let (mut world, fid) = world_with_flight();
    let now = Utc.with_ymd_and_hms(2027, 1, 1, 12, 0, 0).unwrap();
    let plan = world.plan_hold(&[leg(fid, "Y", 5, flex_combo())]).unwrap();
    let hold = world.commit_hold(plan, 5, now, 20, None).unwrap();
    assert_eq!(sellable(&world, fid, "Y"), 95);

    let later = now + chrono::Duration::minutes(21);
    let expired = world.expire_due(later);
    assert_eq!(expired, vec![hold.id]);
    assert_eq!(world.hold(&hold.id).unwrap().status, HoldStatus::Expired);
    assert_eq!(sellable(&world, fid, "Y"), 100);
    world.check_invariants().unwrap();
}

#[test]
fn atomic_multi_leg_sell_all_or_nothing() {
    let (mut world, fid) = world_with_flight();
    let err = world
        .sell_legs(&[
            leg(fid, "Y", 5, empty_combo()),
            leg(fid, "C", 11, empty_combo()),
        ])
        .unwrap_err();
    assert!(matches!(
        err,
        InventoryError::InsufficientAvailability { .. }
    ));
    assert_eq!(sellable(&world, fid, "Y"), 100);
    assert_eq!(sellable(&world, fid, "C"), 10);
}

#[test]
fn atomic_multi_flight_hold_all_or_nothing() {
    let (fid_a, flight_a) = sample_flight();
    let (fid_b, flight_b) = sample_flight();
    let mut world = WorldState::new();
    world.add_flight(flight_a).unwrap();
    world.add_flight(flight_b).unwrap();

    let now = Utc.with_ymd_and_hms(2027, 1, 1, 12, 0, 0).unwrap();
    let err = world
        .plan_hold(&[
            leg(fid_a, "Y", 5, empty_combo()),
            leg(fid_b, "C", 11, empty_combo()),
        ])
        .unwrap_err();
    assert!(matches!(
        err,
        InventoryError::InsufficientAvailability { .. }
    ));
    assert_eq!(sellable(&world, fid_a, "Y"), 100);
    assert_eq!(sellable(&world, fid_b, "C"), 10);

    let plan = world
        .plan_hold(&[
            leg(fid_a, "Y", 5, empty_combo()),
            leg(fid_b, "C", 4, empty_combo()),
        ])
        .unwrap();
    let hold = world.commit_hold(plan, 4, now, 20, None).unwrap();
    assert_eq!(hold.legs.len(), 2);
    assert_eq!(sellable(&world, fid_a, "Y"), 95);
    assert_eq!(sellable(&world, fid_b, "C"), 6);
    world.check_invariants().unwrap();
}

#[test]
fn blocked_seats_reduce_sellable() {
    let (mut world, fid) = world_with_flight();
    let pool_id = world.flight(&fid).unwrap().cabins.get("Y").unwrap().pool.id;
    world
        .flight_mut(&fid)
        .unwrap()
        .cabins
        .get_mut("Y")
        .unwrap()
        .set_blocked(pool_id, 10)
        .unwrap();
    assert_eq!(sellable(&world, fid, "Y"), 90);
    let err = world
        .sell_legs(&[leg(fid, "Y", 91, empty_combo())])
        .unwrap_err();
    assert!(matches!(
        err,
        InventoryError::InsufficientAvailability { .. }
    ));
    world.check_invariants().unwrap();
}

#[test]
fn itinerary_available_is_min_across_legs() {
    let (mut world, fid) = world_with_flight();
    let (fid_b, flight_b) = sample_flight();
    world.add_flight(flight_b).unwrap();
    world
        .sell_legs(&[leg(fid_b, "Y", 30, empty_combo())])
        .unwrap();

    let available = world
        .itinerary_available(&[
            leg(fid, "Y", 1, empty_combo()),
            leg(fid_b, "Y", 1, empty_combo()),
        ])
        .unwrap();
    assert_eq!(available, 70);
}

#[test]
fn unknown_flight_and_cabin_errors() {
    let world = WorldState::new();
    let err = world
        .plan_sell(&[leg(Uuid::new_v4(), "Y", 1, empty_combo())])
        .unwrap_err();
    assert!(matches!(err, InventoryError::InvariantViolation(_)));

    let (world, fid) = world_with_flight();
    let err = world
        .plan_sell(&[leg(fid, "F", 1, empty_combo())])
        .unwrap_err();
    assert!(matches!(err, InventoryError::UnknownCabin(_, _)));
}

#[test]
fn from_seeds_preserves_loaded_state_and_accumulates_holds() {
    let bucket_id = Uuid::new_v4();
    let pool_id = Uuid::new_v4();
    let mut ledger = CabinLedger::from_seeds(
        "Y".to_string(),
        100,
        vec![
            RecordSeed {
                id: bucket_id,
                combination: Some(AttributeCombination::new(&[("refundable", json!(true))])),
                capacity: 40,
                blocked: 0,
                holds: 5,
                confirmed: 10,
                version: 3,
            },
            RecordSeed {
                id: pool_id,
                combination: None,
                capacity: 60,
                blocked: 2,
                holds: 7,
                confirmed: 0,
                version: 4,
            },
        ],
    )
    .unwrap();
    let bucket = ledger.find(bucket_id).unwrap();
    assert_eq!(bucket.state.holds, 5);
    assert_eq!(bucket.state.confirmed, 10);
    assert_eq!(bucket.state.sellable(), 25);
    let pool = ledger.find(pool_id).unwrap();
    assert_eq!(pool.state.sellable(), 51);

    let legs = vec![HoldLeg {
        flight_id: Uuid::new_v4(),
        cabin: "Y".to_string(),
        record_id: pool_id,
        seats: 3,
    }];
    ledger.apply_hold(&legs).unwrap();
    let pool = ledger.find(pool_id).unwrap();
    assert_eq!(pool.state.holds, 10);
    assert_eq!(pool.state.sellable(), 48);
    assert!(ledger.check_floor().is_ok());
}

#[test]
fn from_seeds_rejects_missing_or_duplicate_pool() {
    let id = Uuid::new_v4();
    let seed = RecordSeed {
        id,
        combination: Some(AttributeCombination::new(&[("a", json!("b"))])),
        capacity: 10,
        blocked: 0,
        holds: 0,
        confirmed: 0,
        version: 1,
    };
    let err = CabinLedger::from_seeds("Y".to_string(), 10, vec![seed.clone()]).unwrap_err();
    assert!(matches!(err, InventoryError::InvariantViolation(_)));

    let pool_seed = RecordSeed {
        id: Uuid::new_v4(),
        combination: None,
        capacity: 0,
        blocked: 0,
        holds: 0,
        confirmed: 0,
        version: 1,
    };
    let err = CabinLedger::from_seeds(
        "Y".to_string(),
        10,
        vec![seed.clone(), pool_seed.clone(), pool_seed],
    )
    .unwrap_err();
    assert!(matches!(err, InventoryError::InvariantViolation(_)));
}

#[test]
fn invariants_hold_after_mixed_workload() {
    let (mut world, fid) = world_with_flight();
    let now = Utc.with_ymd_and_hms(2027, 1, 1, 12, 0, 0).unwrap();

    world.sell_legs(&[leg(fid, "Y", 30, flex_combo())]).unwrap();
    let plan = world.plan_hold(&[leg(fid, "Y", 10, flex_combo())]).unwrap();
    let hold = world.commit_hold(plan, 10, now, 20, None).unwrap();
    world.sell_legs(&[leg(fid, "C", 4, flex_combo())]).unwrap();
    world.expire_due(now + chrono::Duration::minutes(25));
    let _ = world.confirm_hold(hold.id);
    world.check_invariants().unwrap();

    let ledger = world.flight(&fid).unwrap().cabins.get("Y").unwrap();
    assert_eq!(ledger.capacity_sum(), ledger.cabin_total);
    for record in ledger.records() {
        assert!(record.state.floor_holds());
    }
}
