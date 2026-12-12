use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use inventory_core::{HoldStatus, RecordType};
use inventory_service::store::{
    demo_ancillary_products, AncillaryConsumeRequest, AppState, AvailabilityLegSpec, HoldLegSpec,
    HoldRequest, InventoryStore, StoreError, DEMO_FLIGHT_ID, DEMO_FLIGHT_ID_RETURN,
};
use uuid::Uuid;

async fn conformance(store: Arc<dyn InventoryStore>) {
    let y_leg = AvailabilityLegSpec {
        flight_id: DEMO_FLIGHT_ID,
        cabin: Some("Y".to_string()),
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
        }])
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::FlightNotFound(_)));

    let err = store
        .availability(&[AvailabilityLegSpec {
            flight_id: DEMO_FLIGHT_ID,
            cabin: Some("F".to_string()),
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
            },
            AvailabilityLegSpec {
                flight_id: DEMO_FLIGHT_ID_RETURN,
                cabin: Some("Y".to_string()),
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

#[tokio::test]
async fn memory_conformance() {
    let state = AppState::memory();
    state.store.reset().await.unwrap();
    conformance(state.store.clone()).await;
    lifecycle_conformance(state.store).await;
}

#[tokio::test]
async fn postgres_conformance() {
    match std::env::var("DATABASE_URL") {
        Ok(url) => {
            let state = AppState::postgres(&url).await.unwrap();
            state.store.reset().await.unwrap();
            conformance(state.store.clone()).await;
            lifecycle_conformance(state.store).await;
        }
        Err(_) => {
            eprintln!("postgres_conformance skipped: DATABASE_URL not set");
        }
    }
}
