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
    serde_json::from_slice(&bytes).unwrap()
}

fn post_json(uri: &str, body: Value) -> Request<Body> {
    Request::post(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn availability_returns_records_and_itinerary_available() {
    let response = seeded_app()
        .oneshot(post_json(
            "/v1/inventory/availability",
            json!({ "itinerary": [{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" }] }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["itinerary_available"], 176);
    let records = body["legs"][0]["records"].as_array().unwrap();
    let y_pool = records
        .iter()
        .find(|r| r["record_type"] == "pool" && r["cabin"] == "Y")
        .unwrap();
    assert_eq!(y_pool["total_capacity"], 54);
    assert_eq!(y_pool["available_seats"], 54);
    let y_buckets: usize = records
        .iter()
        .filter(|r| r["record_type"] == "bucket" && r["cabin"] == "Y")
        .count();
    assert_eq!(y_buckets, 2);
    assert!(records.iter().any(|r| r["cabin"] == "C"));
}

#[tokio::test]
async fn availability_unknown_flight_is_404() {
    let response = seeded_app()
        .oneshot(post_json(
            "/v1/inventory/availability",
            json!({ "itinerary": [{ "flight_id": "00000000-0000-4000-8000-0000000000ff" }] }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = body_json(response).await;
    assert_eq!(body["code"], "flight_not_found");
}

#[tokio::test]
async fn hold_create_get_and_availability_reflection() {
    let state = AppState::memory();
    let app = router(state.clone());

    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/holds",
            json!({
                "legs": [{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" }],
                "seats": 5
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let hold = body_json(response).await;
    assert_eq!(hold["status"], "active");
    assert_eq!(hold["seats"], 5);
    assert_eq!(hold["legs"].as_array().unwrap().len(), 1);
    let hold_id = hold["id"].as_str().unwrap().to_string();

    let response = app
        .clone()
        .oneshot(
            Request::get(format!("/v1/holds/{hold_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let fetched = body_json(response).await;
    assert_eq!(fetched["status"], "active");

    let response = app
        .oneshot(post_json(
            "/v1/inventory/availability",
            json!({ "itinerary": [{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" }] }),
        ))
        .await
        .unwrap();
    let body = body_json(response).await;
    assert_eq!(body["itinerary_available"], 171);
}

#[tokio::test]
async fn hold_oversell_is_409() {
    let response = seeded_app()
        .oneshot(post_json(
            "/v1/holds",
            json!({
                "legs": [{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" }],
                "seats": 177
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = body_json(response).await;
    assert_eq!(body["code"], "conflict");
}

#[tokio::test]
async fn hold_spans_multi_leg_itinerary_atomically() {
    let state = AppState::memory();
    let app = router(state.clone());

    let response = app
        .clone()
        .oneshot(post_json(
            "/v1/holds",
            json!({
                "legs": [
                    { "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" },
                    { "flight_id": DEMO_FLIGHT_ID_RETURN, "cabin": "Y" }
                ],
                "seats": 3
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let hold = body_json(response).await;
    assert_eq!(hold["legs"].as_array().unwrap().len(), 2);

    let response = app
        .oneshot(post_json(
            "/v1/inventory/availability",
            json!({
                "itinerary": [
                    { "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" },
                    { "flight_id": DEMO_FLIGHT_ID_RETURN, "cabin": "Y" }
                ]
            }),
        ))
        .await
        .unwrap();
    let body = body_json(response).await;
    assert_eq!(body["itinerary_available"], 173);
}

#[tokio::test]
async fn health_returns_ok() {
    let response = seeded_app()
        .oneshot(Request::get("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body, json!({"status": "ok"}));
}

#[tokio::test]
async fn guardrails_get_and_put() {
    let state = AppState::memory();
    let app = router(state.clone());

    let response = app
        .clone()
        .oneshot(
            Request::get("/v1/inventory/guardrails")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body.as_array().unwrap().len(), 1);
    assert_eq!(body[0]["capacity_cap_pct"], 15);

    let updated = json!([{
        "id": body[0]["id"],
        "scope_type": "network",
        "scope_ref": null,
        "capacity_cap_pct": 25,
        "rate_limit_minutes": 30,
        "lock_state": "unlocked",
        "locked_by": null,
        "circuit_breaker_threshold": { "max_auto_changes_per_hour": 6 }
    }]);
    let response = app
        .oneshot(
            Request::put("/v1/inventory/guardrails")
                .header("content-type", "application/json")
                .body(Body::from(updated.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body[0]["capacity_cap_pct"], 25);
}

#[tokio::test]
async fn cors_headers_present() {
    let app = seeded_app();

    // OPTIONS preflight request
    let response = app
        .oneshot(
            Request::options("/v1/flights?limit=1")
                .header("Origin", "http://localhost:5173")
                .header("Access-Control-Request-Method", "GET")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers();
    let allow_origin = headers.get("access-control-allow-origin");
    assert!(
        allow_origin.is_some(),
        "Missing Access-Control-Allow-Origin header"
    );
    assert_eq!(allow_origin.unwrap(), "*");
}
