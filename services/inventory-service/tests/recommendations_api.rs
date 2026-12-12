use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use inventory_service::router;
use inventory_service::store::{AppState, DEMO_FLIGHT_ID, DEMO_FLIGHT_ID_RETURN};
use serde_json::{json, Value};
use tower::ServiceExt;

fn seeded_app() -> Router {
    router(AppState::memory())
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    // Try to parse as JSON, return empty object if not JSON
    serde_json::from_slice(&bytes).unwrap_or(serde_json::json!({}))
}

fn post_json(uri: &str, body: Value) -> Request<Body> {
    Request::post(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn get_bucket_id(flight_suffix: u16, cabin_idx: u8, record_idx: u8) -> uuid::Uuid {
    uuid::Uuid::from_u128(
        0x4000_8000_0000_0000_0000_0000_0000_0000
            | ((flight_suffix as u128) << 48)
            | ((cabin_idx as u128) << 40)
            | ((record_idx as u128) << 32),
    )
}

#[tokio::test]
async fn auto_apply_within_cap() {
    let state = AppState::memory();
    let app = router(state.clone());

    // Y value bucket id (cabin_idx=1 for Y, record_idx=1 for value)
    let value_bucket_id = get_bucket_id(0x0101, 1, 1);

    // delta +10 is within 15% cap (26 seats max)
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": 10,
                "model_version": "test-v1"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "auto_applied");
    assert_eq!(body["model_version"], "test-v1");
    assert_eq!(body["guardrail_checks"].as_array().unwrap().len(), 6);
    for check in body["guardrail_checks"].as_array().unwrap() {
        assert!(
            check["passed"].as_bool().unwrap(),
            "check {} should pass: {}",
            check["control"],
            check["detail"]
        );
    }

    // Verify after_state reflects the change
    assert_eq!(body["after_state"]["bucket_capacity"], 80); // 70 + 10
    assert_eq!(body["after_state"]["pool_capacity"], 44); // 54 - 10
    assert_eq!(body["after_state"]["cabin_total"], 176);

    // Verify availability shows the moved capacities
    let response = app
        .oneshot(post_json(
            "/v1/inventory/availability",
            json!({ "itinerary": [{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" }] }),
        ))
        .await
        .unwrap();
    let avail = body_json(response).await;
    let y_pool = avail["legs"][0]["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["record_type"] == "pool" && r["cabin"] == "Y")
        .unwrap();
    assert_eq!(y_pool["total_capacity"], 44);
    let y_value = avail["legs"][0]["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["record_type"] == "bucket" && r["cabin"] == "Y" && r["total_capacity"] == 80)
        .unwrap();
    assert_eq!(y_value["total_capacity"], 80);
}

#[tokio::test]
async fn beyond_cap_pending() {
    let state = AppState::memory();
    let app = router(state.clone());

    let value_bucket_id = get_bucket_id(0x0101, 1, 1);

    // delta +30 exceeds 15% of 176 = 26.4
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": 30
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "pending");
    // capacity_cap should fail, others pass
    let checks: Vec<Value> = body["guardrail_checks"].as_array().unwrap().clone();
    let cap_check = checks
        .iter()
        .find(|c| c["control"] == "capacity_cap")
        .unwrap();
    assert!(!cap_check["passed"].as_bool().unwrap());
    let floor_check = checks
        .iter()
        .find(|c| c["control"] == "floor_invariant")
        .unwrap();
    assert!(floor_check["passed"].as_bool().unwrap());

    // Availability unchanged
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/inventory/availability",
            json!({ "itinerary": [{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" }] }),
        ))
        .await
        .unwrap();
    let avail = body_json(response).await;
    assert_eq!(avail["itinerary_available"], 176);

    // List pending recommendations
    let response = app
        .oneshot(
            Request::get("/v1/ai/recommendations?status=pending")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["status"], "pending");
}

#[tokio::test]
async fn full_closure_pending() {
    let state = AppState::memory();
    let app = router(state.clone());

    let value_bucket_id = get_bucket_id(0x0101, 1, 1); // capacity 70

    // Full closure delta = -70
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": -70
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "pending");
    let checks: Vec<Value> = body["guardrail_checks"].as_array().unwrap().clone();
    let cap_check = checks
        .iter()
        .find(|c| c["control"] == "capacity_cap")
        .unwrap();
    assert!(!cap_check["passed"].as_bool().unwrap());
    assert!(cap_check["detail"]
        .as_str()
        .unwrap()
        .contains("full bucket closure"));
}

#[tokio::test]
async fn floor_rejected() {
    let state = AppState::memory();
    let app = router(state.clone());

    let value_bucket_id = get_bucket_id(0x0101, 1, 1);

    // First create a hold to add committed seats
    let hold_response = app
        .clone()
        .oneshot(post_json(
            "/v1/holds",
            json!({
                "legs": [{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" }],
                "seats": 50
            }),
        ))
        .await
        .unwrap();
    assert_eq!(hold_response.status(), StatusCode::CREATED);

    // Now try to shrink the bucket below committed (70 - 61 = 9 < 50)
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": -61
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "rejected");
    let checks: Vec<Value> = body["guardrail_checks"].as_array().unwrap().clone();
    let floor_check = checks
        .iter()
        .find(|c| c["control"] == "floor_invariant")
        .unwrap();
    assert!(!floor_check["passed"].as_bool().unwrap());
    assert!(floor_check["detail"]
        .as_str()
        .unwrap()
        .contains("bucket capacity would be"));

    // Verify availability unchanged
    let response = app
        .oneshot(post_json(
            "/v1/inventory/availability",
            json!({ "itinerary": [{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" }] }),
        ))
        .await
        .unwrap();
    let avail = body_json(response).await;
    assert_eq!(avail["itinerary_available"], 126); // 176 - 50 hold
}

#[tokio::test]
async fn lock_deferral_pending() {
    let state = AppState::memory();
    let app = router(state.clone());

    let value_bucket_id = get_bucket_id(0x0101, 1, 1);

    // PUT a lock on the network guardrail config
    let guardrails_resp = app
        .clone()
        .oneshot(
            Request::get("/v1/inventory/guardrails")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let guardrails = body_json(guardrails_resp).await;
    let config_id = guardrails[0]["id"].as_str().unwrap();

    let locked_config = json!([{
        "id": config_id,
        "scope_type": "network",
        "scope_ref": null,
        "capacity_cap_pct": 15,
        "rate_limit_minutes": 30,
        "lock_state": "locked",
        "locked_by": null,
        "circuit_breaker_threshold": { "max_auto_changes_per_hour": 6 }
    }]);
    let response = app
        .clone()
        .oneshot(
            Request::put("/v1/inventory/guardrails")
                .header("content-type", "application/json")
                .body(Body::from(locked_config.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // Submit within-cap recommendation - should be pending due to lock
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": 10
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "pending");
    let checks: Vec<Value> = body["guardrail_checks"].as_array().unwrap().clone();
    let lock_check = checks
        .iter()
        .find(|c| c["control"] == "manual_lock")
        .unwrap();
    assert!(!lock_check["passed"].as_bool().unwrap());
    assert!(lock_check["detail"]
        .as_str()
        .unwrap()
        .contains("lock_state=locked"));
}

#[tokio::test]
async fn rate_limit_deferral_pending() {
    let state = AppState::memory();
    let app = router(state.clone());

    let value_bucket_id = get_bucket_id(0x0101, 1, 1);

    // First auto-apply
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": 5
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "auto_applied");

    // Second within 30 minutes - should be pending due to rate limit
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": 5
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "pending");
    let checks: Vec<Value> = body["guardrail_checks"].as_array().unwrap().clone();
    let rate_check = checks
        .iter()
        .find(|c| c["control"] == "rate_limit")
        .unwrap();
    assert!(!rate_check["passed"].as_bool().unwrap());
    assert!(rate_check["detail"]
        .as_str()
        .unwrap()
        .contains("minutes_since_last_auto_apply"));
}

#[tokio::test]
async fn circuit_breaker_deferral_pending() {
    let state = AppState::memory();
    let app = router(state.clone());

    let value_bucket_id = get_bucket_id(0x0101, 1, 1);

    // Create a flight-scoped config with rate_limit_minutes=0 and threshold=1
    let flight_config = json!([{
        "id": uuid::Uuid::new_v4().to_string(),
        "scope_type": "flight",
        "scope_ref": DEMO_FLIGHT_ID.to_string(),
        "capacity_cap_pct": 50,
        "rate_limit_minutes": 0,
        "lock_state": "unlocked",
        "locked_by": null,
        "circuit_breaker_threshold": { "max_auto_changes_per_hour": 1, "action": "pause_and_alert" }
    }]);
    let response = app
        .clone()
        .oneshot(
            Request::put("/v1/inventory/guardrails")
                .header("content-type", "application/json")
                .body(Body::from(flight_config.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // First auto-apply
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": 10
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "auto_applied");

    // Second within hour - should be pending due to circuit breaker
    let response = app
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": 10
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "pending");
    let checks: Vec<Value> = body["guardrail_checks"].as_array().unwrap().clone();
    let circuit_check = checks
        .iter()
        .find(|c| c["control"] == "circuit_breaker")
        .unwrap();
    assert!(!circuit_check["passed"].as_bool().unwrap());
    assert!(circuit_check["detail"]
        .as_str()
        .unwrap()
        .contains("trailing_hour_auto_applies=1"));
}

#[tokio::test]
async fn approve_applies() {
    let state = AppState::memory();
    let app = router(state.clone());

    let value_bucket_id = get_bucket_id(0x0101, 1, 1);

    // Submit beyond-cap recommendation
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": 30
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "pending");
    let rec_id = body["id"].as_str().unwrap();

    // Approve it
    let response = app
        .clone()
        .oneshot(
            Request::post(format!("/v1/ai/recommendations/{rec_id}/approve"))
                .header("content-type", "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["status"], "approved");
    assert_eq!(body["after_state"]["bucket_capacity"], 100); // 70 + 30
    assert_eq!(body["after_state"]["pool_capacity"], 24); // 54 - 30
    assert_eq!(body["after_state"]["cabin_total"], 176);

    // Verify availability
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/inventory/availability",
            json!({ "itinerary": [{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" }] }),
        ))
        .await
        .unwrap();
    let avail = body_json(response).await;
    assert_eq!(avail["itinerary_available"], 176);

    // Approve again -> 409 conflict
    let response = app
        .clone()
        .oneshot(
            Request::post(format!("/v1/ai/recommendations/{rec_id}/approve"))
                .header("content-type", "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = body_json(response).await;
    assert_eq!(body["code"], "conflict");

    // Approve rejected -> 409
    // (need a rejected one first)
}

#[tokio::test]
async fn approve_rejected_is_409() {
    let state = AppState::memory();
    let app = router(state.clone());

    let value_bucket_id = get_bucket_id(0x0101, 1, 1);

    // Create a hold
    let hold_response = app
        .clone()
        .oneshot(post_json(
            "/v1/holds",
            json!({ "legs": [{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" }], "seats": 50 }),
        ))
        .await
        .unwrap();
    let hold = body_json(hold_response).await;

    // Submit floor-violating recommendation -> rejected
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": -61
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "rejected");
    let rec_id = body["id"].as_str().unwrap();

    // Try to approve rejected -> 409
    let response = app
        .clone()
        .oneshot(
            Request::post(format!("/v1/ai/recommendations/{rec_id}/approve"))
                .header("content-type", "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = body_json(response).await;
    assert_eq!(body["code"], "conflict");
}

#[tokio::test]
async fn floor_recheck_on_approve() {
    let state = AppState::memory();
    let app = router(state.clone());

    let value_bucket_id = get_bucket_id(0x0101, 1, 1);

    // Submit within-floor shrink (delta -10: 70 -> 60)
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": -10
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "auto_applied"); // auto applies since within all guardrails
    let rec_id = body["id"].as_str().unwrap();

    // Wait, this auto-applies. Let me make it pending by locking first.
    // Actually for this test, we need a pending recommendation that we can then
    // add holds to breach the floor, then try to approve.
    // Let's use the lock approach.

    // Lock the config
    let guardrails_resp = app
        .clone()
        .oneshot(
            Request::get("/v1/inventory/guardrails")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let guardrails = body_json(guardrails_resp).await;
    let config_id = guardrails[0]["id"].as_str().unwrap();

    let locked_config = json!([{
        "id": config_id,
        "scope_type": "network",
        "scope_ref": null,
        "capacity_cap_pct": 15,
        "rate_limit_minutes": 30,
        "lock_state": "locked",
        "locked_by": null,
        "circuit_breaker_threshold": { "max_auto_changes_per_hour": 6 }
    }]);
    let response = app
        .clone()
        .oneshot(
            Request::put("/v1/inventory/guardrails")
                .header("content-type", "application/json")
                .body(Body::from(locked_config.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // Submit within-floor shrink (now pending due to lock)
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": -10
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "pending");
    let rec_id = body["id"].as_str().unwrap();

    // Now add holds to breach floor if applied (bucket would go 70->60, need >60 committed)
    let hold_response = app
        .clone()
        .oneshot(post_json(
            "/v1/holds",
            json!({ "legs": [{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" }], "seats": 65 }),
        ))
        .await
        .unwrap();
    assert_eq!(hold_response.status(), StatusCode::CREATED);

    // Now approve -> should 409 because floor would be breached
    let response = app
        .clone()
        .oneshot(
            Request::post(format!("/v1/ai/recommendations/{rec_id}/approve"))
                .header("content-type", "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = body_json(response).await;
    assert_eq!(body["code"], "conflict");

    // Recommendation should still be pending
    let response = app
        .clone()
        .oneshot(
            Request::get(format!("/v1/ai/recommendations?status=pending"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body = body_json(response).await;
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["id"], rec_id);
    assert_eq!(body["items"][0]["status"], "pending");

    // Now reject it
    let response = app
        .clone()
        .oneshot(
            Request::post(format!("/v1/ai/recommendations/{rec_id}/reject"))
                .header("content-type", "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["status"], "rejected");

    // Second reject -> 409
    let response = app
        .oneshot(
            Request::post(format!("/v1/ai/recommendations/{rec_id}/reject"))
                .header("content-type", "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn rollback_restores() {
    let state = AppState::memory();
    let app = router(state.clone());

    let value_bucket_id = get_bucket_id(0x0101, 1, 1);

    // Submit auto-apply
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": 10
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "auto_applied");
    let rec_id = body["id"].as_str().unwrap();

    // Verify change applied
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/inventory/availability",
            json!({ "itinerary": [{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" }] }),
        ))
        .await
        .unwrap();
    let avail = body_json(response).await;
    let y_pool = avail["legs"][0]["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["record_type"] == "pool" && r["cabin"] == "Y")
        .unwrap();
    assert_eq!(y_pool["total_capacity"], 44);

    // Rollback
    let response = app
        .clone()
        .oneshot(
            Request::post(format!("/v1/ai/recommendations/{rec_id}/rollback"))
                .header("content-type", "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["status"], "rolled_back");
    assert_eq!(body["after_state"]["bucket_capacity"], 70);
    assert_eq!(body["after_state"]["pool_capacity"], 54);

    // Verify availability restored
    let response = app
        .oneshot(post_json(
            "/v1/inventory/availability",
            json!({ "itinerary": [{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" }] }),
        ))
        .await
        .unwrap();
    let avail = body_json(response).await;
    let y_pool = avail["legs"][0]["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["record_type"] == "pool" && r["cabin"] == "Y")
        .unwrap();
    assert_eq!(y_pool["total_capacity"], 54);
}

#[tokio::test]
async fn rollback_pending_is_409() {
    let state = AppState::memory();
    let app = router(state.clone());

    let value_bucket_id = get_bucket_id(0x0101, 1, 1);

    // Create lock to make it pending
    let guardrails_resp = app
        .clone()
        .oneshot(
            Request::get("/v1/inventory/guardrails")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let guardrails = body_json(guardrails_resp).await;
    let config_id = guardrails[0]["id"].as_str().unwrap();

    let locked_config = json!([{
        "id": config_id,
        "scope_type": "network",
        "scope_ref": null,
        "capacity_cap_pct": 15,
        "rate_limit_minutes": 30,
        "lock_state": "locked",
        "locked_by": null,
        "circuit_breaker_threshold": { "max_auto_changes_per_hour": 6 }
    }]);
    app.clone()
        .oneshot(
            Request::put("/v1/inventory/guardrails")
                .header("content-type", "application/json")
                .body(Body::from(locked_config.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": 10
            }),
        ))
        .await
        .unwrap();
    let body = body_json(response).await;
    assert_eq!(body["status"], "pending");
    let rec_id = body["id"].as_str().unwrap();

    // Rollback pending -> 409
    let response = app
        .oneshot(
            Request::post(format!("/v1/ai/recommendations/{rec_id}/rollback"))
                .header("content-type", "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = body_json(response).await;
    assert_eq!(body["code"], "conflict");
}

#[tokio::test]
async fn rollback_already_rolled_back_is_409() {
    let state = AppState::memory();
    let app = router(state.clone());

    let value_bucket_id = get_bucket_id(0x0101, 1, 1);

    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": 10
            }),
        ))
        .await
        .unwrap();
    let body = body_json(response).await;
    assert_eq!(body["status"], "auto_applied");
    let rec_id = body["id"].as_str().unwrap();

    // First rollback
    let response = app
        .clone()
        .oneshot(
            Request::post(format!("/v1/ai/recommendations/{rec_id}/rollback"))
                .header("content-type", "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // Second rollback -> 409
    let response = app
        .oneshot(
            Request::post(format!("/v1/ai/recommendations/{rec_id}/rollback"))
                .header("content-type", "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = body_json(response).await;
    assert_eq!(body["code"], "conflict");
}

#[tokio::test]
async fn validation_errors() {
    let state = AppState::memory();
    let app = router(state.clone());

    let value_bucket_id = get_bucket_id(0x0101, 1, 1);
    let flex_bucket_id = get_bucket_id(0x0101, 1, 2); // flex bucket
    let pool_bucket_id = get_bucket_id(0x0101, 1, 3); // pool

    // delta = 0 -> 400
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": 0
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = body_json(response).await;
    assert_eq!(body["code"], "invalid_request");

    // Pool record id -> 400
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": pool_bucket_id,
                "delta": 10
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = body_json(response).await;
    assert_eq!(body["code"], "invalid_request");

    // Unknown flight -> 404
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": uuid::Uuid::new_v4(),
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": 10
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = body_json(response).await;
    assert_eq!(body["code"], "flight_not_found");

    // Unknown recommendation id on approve -> 404
    let response = app
        .clone()
        .oneshot(
            Request::post(format!(
                "/v1/ai/recommendations/{}/approve",
                uuid::Uuid::new_v4()
            ))
            .header("content-type", "application/json")
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = body_json(response).await;
    assert_eq!(body["code"], "recommendation_not_found");

    // Invalid status filter -> 400 (axum rejects invalid enum at parse time)
    let response = app
        .clone()
        .oneshot(
            Request::get("/v1/ai/recommendations?status=bogus")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    // This is an axum deserialization error, not our JSON error format
    let body = body_json(response).await;
    // Just verify it's a 400, the message format may vary
}

#[tokio::test]
async fn config_precedence() {
    let state = AppState::memory();
    let app = router(state.clone());

    let value_bucket_id = get_bucket_id(0x0101, 1, 1);
    let flex_bucket_id = get_bucket_id(0x0101, 1, 2);

    // PUT flight-scoped config with 50% cap
    let flight_config = json!([{
        "id": uuid::Uuid::new_v4().to_string(),
        "scope_type": "flight",
        "scope_ref": DEMO_FLIGHT_ID.to_string(),
        "capacity_cap_pct": 50,
        "rate_limit_minutes": 30,
        "lock_state": "unlocked",
        "locked_by": null,
        "circuit_breaker_threshold": { "max_auto_changes_per_hour": 6 }
    }]);
    let response = app
        .clone()
        .oneshot(
            Request::put("/v1/inventory/guardrails")
                .header("content-type", "application/json")
                .body(Body::from(flight_config.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // delta +30 ( > 15% of 176 but < 50%) -> auto_applied with flight config
    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": 30
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "auto_applied");

    // Now add bucket-scoped config with 5% cap (should override flight config)
    let bucket_config = json!([{
        "id": uuid::Uuid::new_v4().to_string(),
        "scope_type": "bucket",
        "scope_ref": value_bucket_id.to_string(),
        "capacity_cap_pct": 5,
        "rate_limit_minutes": 30,
        "lock_state": "unlocked",
        "locked_by": null,
        "circuit_breaker_threshold": { "max_auto_changes_per_hour": 6 }
    }]);
    let response = app
        .clone()
        .oneshot(
            Request::put("/v1/inventory/guardrails")
                .header("content-type", "application/json")
                .body(Body::from(bucket_config.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    // Same delta +30 now exceeds both capacity cap (5% of 176 = 8) AND
    // would make pool negative (24 - 30 = -6), so floor invariant fails -> rejected
    let response = app
        .oneshot(post_json(
            "/v1/ai/recommendations",
            json!({
                "flight_id": DEMO_FLIGHT_ID,
                "cabin": "Y",
                "record_id": value_bucket_id,
                "delta": 30
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["status"], "rejected");
    // Both capacity_cap and floor_invariant should fail
    let checks: Vec<Value> = body["guardrail_checks"].as_array().unwrap().clone();
    let cap_check = checks
        .iter()
        .find(|c| c["control"] == "capacity_cap")
        .unwrap();
    assert!(!cap_check["passed"].as_bool().unwrap());
    let floor_check = checks
        .iter()
        .find(|c| c["control"] == "floor_invariant")
        .unwrap();
    assert!(!floor_check["passed"].as_bool().unwrap());
}

#[tokio::test]
async fn listing_pagination() {
    let state = AppState::memory();
    let app = router(state.clone());

    let value_bucket_id = get_bucket_id(0x0101, 1, 1);

    // Create multiple recommendations
    for i in 0..3 {
        let response = app
            .clone()
            .oneshot(post_json(
                "/v1/ai/recommendations",
                json!({
                    "flight_id": DEMO_FLIGHT_ID,
                    "cabin": "Y",
                    "record_id": value_bucket_id,
                    "delta": 5 + i
                }),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
    }

    // List with limit=1
    let response = app
        .clone()
        .oneshot(
            Request::get("/v1/ai/recommendations?limit=1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert!(body["next_cursor"].as_str().is_some());

    // Follow cursor
    let cursor = body["next_cursor"].as_str().unwrap();
    let response = app
        .clone()
        .oneshot(
            Request::get(format!("/v1/ai/recommendations?limit=1&cursor={cursor}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["items"].as_array().unwrap().len(), 1);

    // Filter by status
    let response = app
        .oneshot(
            Request::get("/v1/ai/recommendations?status=auto_applied")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    for item in body["items"].as_array().unwrap() {
        assert_eq!(item["status"], "auto_applied");
    }
}
