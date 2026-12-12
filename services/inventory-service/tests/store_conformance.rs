use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use inventory_core::{HoldStatus, RecordType};
use inventory_service::store::{
    demo_ancillary_products, AncillaryConsumeRequest, AppState, AvailabilityLegSpec, HoldLegSpec,
    HoldRequest, InventoryStore, OdAllocationCreateData, OdAllocationListQuery,
    OdAllocationUpdateData, StoreError, DEMO_ALLOCATION_ID, DEMO_FLIGHT_ID, DEMO_FLIGHT_ID_RETURN,
    DEMO_OD_PAIR_ID,
};
use serde_json::Value;
use sqlx::Row;
use uuid::Uuid;

async fn conformance(store: Arc<dyn InventoryStore>) {
    let y_leg = AvailabilityLegSpec {
        flight_id: DEMO_FLIGHT_ID,
        cabin: Some("Y".to_string()),
        od_pair_id: None,
    };

    let result = store
        .availability(std::slice::from_ref(&y_leg))
        .await
        .unwrap();
    assert_eq!(result.itinerary_available, 176);
    let records = &result.legs[0].records;
    let y_pool = records
        .iter()
        .find(|r| r.record_type == RecordType::Pool && r.cabin == "Y")
        .unwrap();
    assert_eq!(y_pool.total_capacity, 54);
    assert_eq!(y_pool.available_seats, 54);
    assert_eq!(
        records
            .iter()
            .filter(|r| r.cabin == "Y" && r.record_type == RecordType::Bucket)
            .count(),
        2
    );

    let err = store
        .availability(&[AvailabilityLegSpec {
            flight_id: Uuid::new_v4(),
            cabin: None,
            od_pair_id: None,
        }])
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::FlightNotFound(_)));

    let err = store
        .availability(&[AvailabilityLegSpec {
            flight_id: DEMO_FLIGHT_ID,
            cabin: Some("F".to_string()),
            od_pair_id: None,
        }])
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::CabinNotFound { .. }));

    let hold = store
        .create_hold(HoldRequest {
            legs: vec![HoldLegSpec {
                flight_id: DEMO_FLIGHT_ID,
                cabin: "Y".to_string(),
                attributes: BTreeMap::new(),
            }],
            seats: 7,
            ttl_minutes: 20,
            offer_id: None,
        })
        .await
        .unwrap();
    assert_eq!(hold.status, HoldStatus::Active);
    assert_eq!(hold.legs.len(), 1);
    assert!(hold.expires_at > Utc::now());

    let fetched = store.get_hold(hold.id).await.unwrap().unwrap();
    assert_eq!(fetched.status, HoldStatus::Active);
    assert_eq!(fetched.seats, 7);

    let after = store
        .availability(std::slice::from_ref(&y_leg))
        .await
        .unwrap();
    assert_eq!(after.itinerary_available, 169);

    let err = store
        .create_hold(HoldRequest {
            legs: vec![HoldLegSpec {
                flight_id: DEMO_FLIGHT_ID,
                cabin: "Y".to_string(),
                attributes: BTreeMap::new(),
            }],
            seats: 500,
            ttl_minutes: 20,
            offer_id: None,
        })
        .await
        .unwrap_err();
    // Q26=A: an empty-attribute demand is consistent with every bucket, so
    // the 500-seat oversell draws across the whole cabin hierarchy (2 buckets
    // + pool = 169 sellable after the 7-seat hold) before failing. Under the
    // pre-N3 pool-only matching this error reported 47.
    assert!(
        matches!(
            err,
            StoreError::InsufficientAvailability {
                requested: 500,
                available: 169,
                ..
            }
        ),
        "unexpected oversell error: {err:?}"
    );

    let multi_leg = store
        .create_hold(HoldRequest {
            legs: vec![
                HoldLegSpec {
                    flight_id: DEMO_FLIGHT_ID,
                    cabin: "Y".to_string(),
                    attributes: BTreeMap::new(),
                },
                HoldLegSpec {
                    flight_id: DEMO_FLIGHT_ID_RETURN,
                    cabin: "Y".to_string(),
                    attributes: BTreeMap::new(),
                },
            ],
            seats: 3,
            ttl_minutes: 20,
            offer_id: None,
        })
        .await
        .unwrap();
    assert_eq!(multi_leg.legs.len(), 2);
    let itinerary = store
        .availability(&[
            AvailabilityLegSpec {
                flight_id: DEMO_FLIGHT_ID,
                cabin: Some("Y".to_string()),
                od_pair_id: None,
            },
            AvailabilityLegSpec {
                flight_id: DEMO_FLIGHT_ID_RETURN,
                cabin: Some("Y".to_string()),
                od_pair_id: None,
            },
        ])
        .await
        .unwrap();
    assert_eq!(itinerary.itinerary_available, 166);

    let short_lived = store
        .create_hold(HoldRequest {
            legs: vec![HoldLegSpec {
                flight_id: DEMO_FLIGHT_ID,
                cabin: "Y".to_string(),
                attributes: BTreeMap::new(),
            }],
            seats: 2,
            ttl_minutes: 0,
            offer_id: None,
        })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let after_expiry = store
        .availability(std::slice::from_ref(&y_leg))
        .await
        .unwrap();
    assert_eq!(after_expiry.itinerary_available, 166);
    let expired_hold = store.get_hold(short_lived.id).await.unwrap().unwrap();
    assert_eq!(expired_hold.status, HoldStatus::Expired);

    let guardrails = store.guardrails_get().await.unwrap();
    assert_eq!(guardrails.len(), 1);
    assert_eq!(guardrails[0].capacity_cap_pct, 15);
    let mut updated = guardrails[0].clone();
    updated.capacity_cap_pct = 25;
    let guardrails = store.guardrails_put(vec![updated]).await.unwrap();
    assert_eq!(guardrails[0].capacity_cap_pct, 25);

    let active = store.list_holds(Some("active")).await.unwrap();
    assert_eq!(active.len(), 2);
    let expired = store.list_holds(Some("expired")).await.unwrap();
    assert_eq!(expired.len(), 1);
    let all = store.list_holds(None).await.unwrap();
    assert_eq!(all.len(), 3);
}

async fn y_available(store: &Arc<dyn InventoryStore>) -> u32 {
    store
        .availability(&[AvailabilityLegSpec {
            flight_id: DEMO_FLIGHT_ID,
            cabin: Some("Y".to_string()),
            od_pair_id: None,
        }])
        .await
        .unwrap()
        .itinerary_available
}

fn y_hold(seats: u32) -> HoldRequest {
    HoldRequest {
        legs: vec![HoldLegSpec {
            flight_id: DEMO_FLIGHT_ID,
            cabin: "Y".to_string(),
            attributes: BTreeMap::new(),
        }],
        seats,
        ttl_minutes: 20,
        offer_id: None,
    }
}

/// N3c/N3d lifecycle conformance: the two-step hold lifecycle (FR-HLD-07 /
/// AC-07 / EC-03 / EC-14 — confirm / release and their 409 failure modes)
/// plus ancillary count caps (Q27=A). Runs after `conformance`, which leaves
/// 2 active + 1 expired hold behind on the demo network.
async fn lifecycle_conformance(store: Arc<dyn InventoryStore>) {
    // -- confirm: active -> confirmed; held seats are promoted (holds ->
    //    confirmed), so sellable availability does not move again ----------
    let hold = store.create_hold(y_hold(5)).await.unwrap();
    let held = y_available(&store).await;
    let confirmed = store.confirm_hold(hold.id, None).await.unwrap();
    assert_eq!(confirmed.status, HoldStatus::Confirmed);
    assert!(confirmed.created_by_order.is_none());
    assert_eq!(y_available(&store).await, held);

    // Re-confirming a confirmed hold -> HoldNotActive (EC-14 clean failure).
    let err = store.confirm_hold(hold.id, None).await.unwrap_err();
    assert!(matches!(err, StoreError::HoldNotActive { .. }));
    // Releasing a confirmed hold -> HoldNotActive.
    let err = store.release_hold(hold.id).await.unwrap_err();
    assert!(matches!(err, StoreError::HoldNotActive { .. }));

    // Confirming with an order link (N7 traceability) records the order.
    let linked = store.create_hold(y_hold(3)).await.unwrap();
    let order_id = Uuid::new_v4();
    let confirmed = store.confirm_hold(linked.id, Some(order_id)).await.unwrap();
    assert_eq!(confirmed.status, HoldStatus::Confirmed);
    assert_eq!(confirmed.created_by_order, Some(order_id));
    assert_eq!(y_available(&store).await, held - 3);

    // The promoted seats are visible as confirmed on the Y records (the
    // conformance run above leaves none confirmed; 5 + 3 promoted here).
    let av = store
        .availability(&[AvailabilityLegSpec {
            flight_id: DEMO_FLIGHT_ID,
            cabin: Some("Y".to_string()),
            od_pair_id: None,
        }])
        .await
        .unwrap();
    let confirmed_total: u32 = av.legs[0].records.iter().map(|r| r.confirmed_seats).sum();
    assert_eq!(confirmed_total, 8);

    // -- release: active -> released; seats return to sellable (EC-03) -----
    let hold = store.create_hold(y_hold(4)).await.unwrap();
    let before = y_available(&store).await;
    let released = store.release_hold(hold.id).await.unwrap();
    assert_eq!(released.status, HoldStatus::Released);
    assert_eq!(y_available(&store).await, before + 4);

    // Double release -> HoldNotActive; unknown hold -> HoldNotFound.
    let err = store.release_hold(hold.id).await.unwrap_err();
    assert!(matches!(err, StoreError::HoldNotActive { .. }));
    let err = store.release_hold(Uuid::new_v4()).await.unwrap_err();
    assert!(matches!(err, StoreError::HoldNotFound(_)));
    let err = store.confirm_hold(Uuid::new_v4(), None).await.unwrap_err();
    assert!(matches!(err, StoreError::HoldNotFound(_)));

    // -- ancillary caps (Q27=A): eager per-cabin count caps ----------------
    let caps = store.list_ancillary_caps(DEMO_FLIGHT_ID).await.unwrap();
    // 3 cabins × 5 active ancillary products, opened eagerly at seed time.
    assert_eq!(caps.len(), 15);
    let seats_before = y_available(&store).await;

    let (bag_id, bag_code, bag_cap) = demo_ancillary_products()
        .into_iter()
        .find(|(_, code, _)| *code == "AX-BAG-STD")
        .unwrap();
    let bag = caps
        .iter()
        .find(|c| c.cabin == "Y" && c.product_id == bag_id)
        .unwrap();
    assert_eq!(bag.product_code, bag_code);
    assert_eq!(bag.total_capacity, bag_cap);
    assert_eq!(bag.available_units, bag_cap);
    assert_eq!(bag.sold_units, 0);

    // Consume within the cap: sold rises, availability drops by the same
    // amount, version advances.
    let consumed = store
        .consume_ancillary(AncillaryConsumeRequest {
            flight_id: DEMO_FLIGHT_ID,
            cabin: "Y".to_string(),
            product_id: bag_id,
            units: 10,
        })
        .await
        .unwrap();
    assert_eq!(consumed.sold_units, 10);
    assert_eq!(consumed.available_units, bag_cap - 10);
    assert_eq!(consumed.version, bag.version + 1);

    // Consume beyond the remaining cap -> InsufficientAvailability, nothing
    // consumed by the failed attempt.
    let err = store
        .consume_ancillary(AncillaryConsumeRequest {
            flight_id: DEMO_FLIGHT_ID,
            cabin: "Y".to_string(),
            product_id: bag_id,
            units: bag_cap - 9, // one unit beyond the remaining 30
        })
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            StoreError::InsufficientAvailability {
                requested,
                available,
                ..
            } if requested == bag_cap - 9 && available == bag_cap - 10
        ),
        "unexpected cap error: {err:?}"
    );
    let unchanged = store
        .list_ancillary_caps(DEMO_FLIGHT_ID)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.cabin == "Y" && c.product_id == bag_id)
        .unwrap();
    assert_eq!(unchanged.sold_units, 10);
    assert_eq!(unchanged.available_units, bag_cap - 10);

    // Restore returns units; restoring beyond zero saturates (N7 cancels).
    let restored = store
        .restore_ancillary(AncillaryConsumeRequest {
            flight_id: DEMO_FLIGHT_ID,
            cabin: "Y".to_string(),
            product_id: bag_id,
            units: 10,
        })
        .await
        .unwrap();
    assert_eq!(restored.sold_units, 0);
    assert_eq!(restored.available_units, bag_cap);
    let restored = store
        .restore_ancillary(AncillaryConsumeRequest {
            flight_id: DEMO_FLIGHT_ID,
            cabin: "Y".to_string(),
            product_id: bag_id,
            units: 5,
        })
        .await
        .unwrap();
    assert_eq!(restored.sold_units, 0);

    // Ancillary consumption never touches the seat ledger (Q27=A): seat
    // availability is unchanged throughout the cap exercises.
    assert_eq!(y_available(&store).await, seats_before);

    // Unknown flight -> FlightNotFound on both backends.
    let err = store.list_ancillary_caps(Uuid::new_v4()).await.unwrap_err();
    assert!(matches!(err, StoreError::FlightNotFound(_)));
}

/// O&D allocation conformance (job-10 slice): create/list/get/update,
/// duplicate-409, stale-version-409 and the constrained-availability minimum
/// behave identically on both backends. Runs AFTER `reset()` so the demo
/// pair/allocation are the only OD rows (see the callers).
async fn od_allocation_conformance(store: Arc<dyn InventoryStore>) {
    use chrono::TimeZone;

    // Demo seed present exactly once (Req 11).
    let demo = store
        .get_od_allocation(DEMO_ALLOCATION_ID)
        .await
        .unwrap()
        .expect("demo allocation seeded");
    assert_eq!(demo.od_pair_id, DEMO_OD_PAIR_ID);
    assert_eq!(demo.leg_id, DEMO_FLIGHT_ID);
    assert_eq!(demo.cabin, "Y");
    assert_eq!(demo.allocation_limit, 10);
    assert_eq!(demo.version, 1);

    // Constrained availability: demo limit 10 binds against sellable 176
    // (fresh reset state — no holds yet in this section).
    let constrained = store
        .availability(&[AvailabilityLegSpec {
            flight_id: DEMO_FLIGHT_ID,
            cabin: Some("Y".to_string()),
            od_pair_id: Some(DEMO_OD_PAIR_ID),
        }])
        .await
        .unwrap();
    assert_eq!(constrained.legs[0].od_constrained_available, Some(10));
    assert_eq!(constrained.itinerary_available, 176);

    // Create an in-effect allocation with a later effective_from so it wins
    // over the demo row for the same triple.
    let created = store
        .create_od_allocation(OdAllocationCreateData {
            od_pair_id: DEMO_OD_PAIR_ID,
            leg_id: DEMO_FLIGHT_ID,
            cabin: "Y".to_string(),
            allocation_limit: 5,
            nesting_rule: Some(serde_json::json!({"protect": true})),
            effective_from: Some(Utc.with_ymd_and_hms(2021, 1, 1, 0, 0, 0).unwrap()),
            effective_to: None,
        })
        .await
        .unwrap();
    assert_eq!(created.version, 1);
    assert_eq!(created.allocation_limit, 5);
    assert_eq!(created.nesting_rule, serde_json::json!({"protect": true}));

    let fetched = store.get_od_allocation(created.id).await.unwrap().unwrap();
    assert_eq!(fetched, created);

    // Duplicate (pair, leg, cabin, effective_from) -> Conflict on both backends.
    let err = store
        .create_od_allocation(OdAllocationCreateData {
            od_pair_id: DEMO_OD_PAIR_ID,
            leg_id: DEMO_FLIGHT_ID,
            cabin: "Y".to_string(),
            allocation_limit: 99,
            nesting_rule: None,
            effective_from: Some(Utc.with_ymd_and_hms(2021, 1, 1, 0, 0, 0).unwrap()),
            effective_to: None,
        })
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Conflict(_)), "dup: {err:?}");

    // The later in-effect row now wins: constrained = min(176, 5).
    let constrained = store
        .availability(&[AvailabilityLegSpec {
            flight_id: DEMO_FLIGHT_ID,
            cabin: Some("Y".to_string()),
            od_pair_id: Some(DEMO_OD_PAIR_ID),
        }])
        .await
        .unwrap();
    assert_eq!(constrained.legs[0].od_constrained_available, Some(5));

    // List + filter: demo pair returns both rows; unknown pair returns empty.
    let page = store
        .list_od_allocations(&OdAllocationListQuery {
            od_pair_id: Some(DEMO_OD_PAIR_ID),
            cursor: None,
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.next_cursor.is_none());
    let empty = store
        .list_od_allocations(&OdAllocationListQuery {
            od_pair_id: Some(Uuid::new_v4()),
            cursor: None,
            limit: None,
        })
        .await
        .unwrap();
    assert!(empty.items.is_empty());
    assert!(empty.next_cursor.is_none());

    // Update happy path: version increments by exactly 1.
    let updated = store
        .update_od_allocation(
            created.id,
            OdAllocationUpdateData {
                od_pair_id: None,
                leg_id: None,
                cabin: None,
                allocation_limit: Some(7),
                nesting_rule: None,
                effective_from: None,
                effective_to: None,
                expected_version: 1,
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.allocation_limit, 7);
    assert_eq!(updated.version, 2);
    assert_eq!(updated.nesting_rule, serde_json::json!({"protect": true}));

    // Stale version -> Conflict, stored row unchanged.
    let err = store
        .update_od_allocation(
            created.id,
            OdAllocationUpdateData {
                od_pair_id: None,
                leg_id: None,
                cabin: None,
                allocation_limit: Some(999),
                nesting_rule: None,
                effective_from: None,
                effective_to: None,
                expected_version: 1,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Conflict(_)), "stale: {err:?}");
    let after = store.get_od_allocation(created.id).await.unwrap().unwrap();
    assert_eq!(after.allocation_limit, 7);
    assert_eq!(after.version, 2);

    // Unknown allocation id -> AllocationNotFound; unknown pair -> OdPairNotFound.
    assert!(store
        .get_od_allocation(Uuid::new_v4())
        .await
        .unwrap()
        .is_none());
    let err = store
        .update_od_allocation(
            Uuid::new_v4(),
            OdAllocationUpdateData {
                od_pair_id: None,
                leg_id: None,
                cabin: None,
                allocation_limit: Some(1),
                nesting_rule: None,
                effective_from: None,
                effective_to: None,
                expected_version: 1,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::AllocationNotFound(_)));

    // Unknown pair on availability (with cabin) -> OdPairNotFound.
    let err = store
        .availability(&[AvailabilityLegSpec {
            flight_id: DEMO_FLIGHT_ID,
            cabin: Some("Y".to_string()),
            od_pair_id: Some(Uuid::new_v4()),
        }])
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::OdPairNotFound(_)));
}

#[tokio::test]
async fn memory_conformance() {
    let state = AppState::memory();
    state.store.reset().await.unwrap();
    conformance(state.store.clone()).await;
    lifecycle_conformance(state.store.clone()).await;
    // OD section needs a clean slate (demo rows only, no holds): reset first.
    state.store.reset().await.unwrap();
    od_allocation_conformance(state.store).await;
}

#[tokio::test]
async fn postgres_conformance() {
    match std::env::var("DATABASE_URL") {
        Ok(url) => {
            let state = AppState::postgres(&url).await.unwrap();
            state.store.reset().await.unwrap();
            conformance(state.store.clone()).await;
            lifecycle_conformance(state.store.clone()).await;
            state.store.reset().await.unwrap();
            od_allocation_conformance(state.store).await;
        }
        Err(_) => {
            eprintln!("postgres_conformance skipped: DATABASE_URL not set");
        }
    }
}

/// Asserts `inventory.seat.allocated` / `inventory.seat.released` outbox rows
/// are written atomically with each seat state mutation in `PostgresStore`.
#[tokio::test]
async fn postgres_seat_outbox_events() {
    match std::env::var("DATABASE_URL") {
        Ok(url) => {
            let state = AppState::postgres(&url).await.unwrap();
            let store = state.postgres.unwrap();
            store.reset().await.unwrap();

            // Hold 5 seats on DEMO_FLIGHT_ID cabin Y -> expect seat.allocated.
            let hold = store.create_hold(y_hold(5)).await.unwrap();
            let rows = outbox_rows(&store.pool(), "inventory.seat.allocated").await;
            assert!(!rows.is_empty(), "no seat.allocated rows after create_hold");
            assert_allocated(&rows, &hold);

            // Confirm the hold -> expect another seat.allocated row.
            store.confirm_hold(hold.id, None).await.unwrap();
            let rows = outbox_rows(&store.pool(), "inventory.seat.allocated").await;
            assert!(
                rows.iter().any(|r| { payload_contains(r, &hold, 5) }),
                "no seat.allocated row for confirmed hold"
            );

            // Release a hold -> expect seat.released.
            let hold = store.create_hold(y_hold(4)).await.unwrap();
            store.release_hold(hold.id).await.unwrap();
            let rows = outbox_rows(&store.pool(), "inventory.seat.released").await;
            assert!(!rows.is_empty(), "no seat.released rows after release_hold");
            assert_released(&rows, &hold);

            // Expire a hold (TTL 0) -> expect seat.released.
            let hold = store
                .create_hold(HoldRequest {
                    legs: vec![HoldLegSpec {
                        flight_id: DEMO_FLIGHT_ID,
                        cabin: "Y".to_string(),
                        attributes: BTreeMap::new(),
                    }],
                    seats: 2,
                    ttl_minutes: 0,
                    offer_id: None,
                })
                .await
                .unwrap();
            let expired = store.expire_due(Utc::now()).await;
            assert!(expired.is_ok(), "expire_due failed: {expired:?}");
            let rows = outbox_rows(&store.pool(), "inventory.seat.released").await;
            assert!(
                rows.iter().any(|r| { payload_contains(r, &hold, 2) }),
                "no seat.released row for expired hold"
            );
        }
        Err(_) => {
            eprintln!(
                "postgres_seat_outbox_events skipped: DATABASE_URL not set \
                 (export DATABASE_URL=postgres://... to run the postgres conformance)"
            );
        }
    }
}

/// Fetch all `outbox_events` rows for a given `event_subject`.
async fn outbox_rows(pool: &sqlx::PgPool, subject: &str) -> Vec<sqlx::postgres::PgRow> {
    sqlx::query("SELECT * FROM outbox_events WHERE event_subject = $1")
        .bind(subject)
        .fetch_all(pool)
        .await
        .expect("outbox_events query failed")
}

/// Assert an `inventory.seat.allocated` payload matches `hold`/`seats`.
fn assert_allocated(rows: &[sqlx::postgres::PgRow], hold: &inventory_service::store::HoldRecord) {
    assert!(
        rows.iter().any(|r| payload_contains(r, hold, hold.seats)),
        "no seat.allocated row matching hold {} with {} seats",
        hold.id,
        hold.seats
    );
}

/// Assert an `inventory.seat.released` payload matches `hold`/`seats`.
fn assert_released(rows: &[sqlx::postgres::PgRow], hold: &inventory_service::store::HoldRecord) {
    assert!(
        rows.iter().any(|r| payload_contains(r, hold, hold.seats)),
        "no seat.released row matching hold {} with {} seats",
        hold.id,
        hold.seats
    );
}

/// Returns true if row `r` holds a seat event payload whose `flight_id` matches
/// one of `hold`'s legs and whose `cabin`/`seats` match the `seats` argument.
fn payload_contains(
    r: &sqlx::postgres::PgRow,
    hold: &inventory_service::store::HoldRecord,
    seats: u32,
) -> bool {
    let Ok(payload) = r.try_get::<Value, _>("payload") else {
        return false;
    };
    let Ok(subject) = r.try_get::<String, _>("event_subject") else {
        return false;
    };
    let Ok(aggregate_type) = r.try_get::<String, _>("aggregate_type") else {
        return false;
    };
    let Ok(aggregate_id) = r.try_get::<uuid::Uuid, _>("aggregate_id") else {
        return false;
    };

    if subject != "inventory.seat.allocated" && subject != "inventory.seat.released" {
        return false;
    }
    if aggregate_type != "inventory" {
        return false;
    }
    let payload_flight = payload.get("flight_id").and_then(|v| v.as_str());
    let payload_cabin = payload.get("cabin").and_then(|v| v.as_str());
    let payload_seats = payload.get("seats").and_then(|v| v.as_u64());

    hold.legs.iter().any(|leg| {
        leg.flight_id == aggregate_id
            && payload_flight == Some(&leg.flight_id.to_string())
            && payload_cabin == Some(&leg.cabin)
            && payload_seats == Some(seats as u64)
    })
}
