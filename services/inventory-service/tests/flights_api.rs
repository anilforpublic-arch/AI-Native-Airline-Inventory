//! N2 router-level tests for flight management (PRD §4.6.9, FR-FLT-01..05)
//! against the in-memory backend — the same happy paths, boundary and error
//! cases the Playwright suite (N15) will exercise against the running
//! Postgres-backed service.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use inventory_service::router;
use inventory_service::store::{AppState, DEMO_FLIGHT_ID};
use serde_json::{json, Value};
use tower::ServiceExt;

fn app() -> Router {
    router(AppState::memory())
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn get(uri: &str) -> Request<Body> {
    Request::builder()
        .method(axum::http::Method::GET)
        .uri(uri)
        .body(Body::empty())
        .unwrap()
}

fn post_json(uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(axum::http::Method::POST)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn put_json(uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(axum::http::Method::PUT)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn valid_create(number: &str) -> Value {
    json!({
        "flight_number": number,
        "departure_date": "2027-03-01",
        "departure_airport": "DEN",
        "arrival_airport": "LAS",
        "departure_time": "06:00",
        "arrival_time": "08:15",
        "aircraft_type": "A321neo",
        "total_seats": { "Y": 176, "W": 12, "C": 12 }
    })
}

/// Create a flight through the API and return its id.
async fn create_flight(router: &Router, number: &str) -> String {
    let response = router
        .clone()
        .oneshot(post_json("/v1/flights", valid_create(number)))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    body["id"].as_str().unwrap().to_string()
}

async fn availability_y(router: &Router, flight_id: &str) -> Value {
    let response = router
        .clone()
        .oneshot(post_json(
            "/v1/inventory/availability",
            json!({ "itinerary": [{ "flight_id": flight_id, "cabin": "Y" }] }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    body_json(response).await
}

#[tokio::test]
async fn create_flight_opens_model_c_inventory() {
    let router = app();
    let flight_id = create_flight(&router, "AX900").await;

    // GET by id returns the created entity.
    let response = router
        .clone()
        .oneshot(get(&format!("/v1/flights/{flight_id}")))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["flight_number"], "AX900");
    assert_eq!(body["status"], "scheduled");
    assert_eq!(body["total_seats"]["Y"], 176);
    assert_eq!(body["departure_date"], "2027-03-01");

    // Inventory opened with fixture-mirroring splits: Y 70 + 52 buckets + 54
    // pool = 176 (same math the seeded network uses).
    let availability = availability_y(&router, &flight_id).await;
    assert_eq!(availability["itinerary_available"], 176);
    let records = availability["legs"][0]["records"].as_array().unwrap();
    assert!(!records.is_empty());
    let y_pool = records
        .iter()
        .find(|r| r["record_type"] == "pool" && r["cabin"] == "Y")
        .unwrap();
    assert_eq!(y_pool["total_capacity"], 54);
    let bucket_total: u64 = records
        .iter()
        .filter(|r| r["record_type"] == "bucket" && r["cabin"] == "Y")
        .map(|r| r["total_capacity"].as_u64().unwrap())
        .sum();
    assert_eq!(bucket_total, 122);
    // W cabin opened too (premium_flex 50% + pool = 6 + 6).
    let w_pool = records
        .iter()
        .find(|r| r["record_type"] == "pool" && r["cabin"] == "W")
        .unwrap();
    assert_eq!(w_pool["total_capacity"], 6);
}

#[tokio::test]
async fn create_flight_validation_errors() {
    let router = app();

    // Lowercase airport -> 400 invalid_request (DD-07 body).
    let mut bad = valid_create("AX901");
    bad["departure_airport"] = json!("den");
    let response = router
        .clone()
        .oneshot(post_json("/v1/flights", bad))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["code"], "invalid_request");

    // Unparseable date -> 400.
    let mut bad = valid_create("AX902");
    bad["departure_date"] = json!("01-03-2027");
    let response = router
        .clone()
        .oneshot(post_json("/v1/flights", bad))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // Unparseable time -> 400.
    let mut bad = valid_create("AX902");
    bad["departure_time"] = json!("6 o'clock");
    let response = router
        .clone()
        .oneshot(post_json("/v1/flights", bad))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // Zero cabin total -> 400.
    let mut bad = valid_create("AX903");
    bad["total_seats"] = json!({ "Y": 0 });
    let response = router
        .clone()
        .oneshot(post_json("/v1/flights", bad))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // Empty total_seats -> 400.
    let mut bad = valid_create("AX904");
    bad["total_seats"] = json!({});
    let response = router
        .clone()
        .oneshot(post_json("/v1/flights", bad))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn list_flights_filters_and_pagination() {
    let router = app();
    create_flight(&router, "AX900").await;

    // Date window containing the new flight also contains the demo seeds.
    let response = router
        .clone()
        .oneshot(get(
            "/v1/flights?date_from=2027-01-01&date_to=2027-12-31&limit=100",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    let items = body["items"].as_array().unwrap();
    assert!(items.len() >= 3); // 2 demo + 1 created
    assert!(items.iter().any(|i| i["flight_number"] == "AX900"));
    assert!(body["next_cursor"].is_null());

    // Date window excluding everything -> empty page.
    let response = router
        .clone()
        .oneshot(get("/v1/flights?date_from=2030-01-01&date_to=2030-01-02"))
        .await
        .unwrap();
    let body = body_json(response).await;
    assert_eq!(body["items"].as_array().unwrap().len(), 0);

    // Route filter (PRD §4.6.9 flight list filters).
    let response = router
        .clone()
        .oneshot(get("/v1/flights?origin=DEN&destination=LAS&limit=100"))
        .await
        .unwrap();
    let body = body_json(response).await;
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["flight_number"], "AX900");

    // Invalid status filter -> 400.
    let response = router
        .clone()
        .oneshot(get("/v1/flights?status=deleted"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // Cursor pagination: limit=1 yields next_cursor, and following it moves
    // forward to a different flight.
    let response = router
        .clone()
        .oneshot(get("/v1/flights?limit=1"))
        .await
        .unwrap();
    let body = body_json(response).await;
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    let first_id = body["items"][0]["id"].clone();
    let cursor = body["next_cursor"].as_str().unwrap().to_string();
    let response = router
        .clone()
        .oneshot(get(&format!("/v1/flights?limit=1&cursor={cursor}")))
        .await
        .unwrap();
    let body = body_json(response).await;
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_ne!(body["items"][0]["id"], first_id);

    // Garbage cursor -> 400.
    let response = router
        .clone()
        .oneshot(get("/v1/flights?cursor=abc"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn get_and_update_unknown_flight_are_404() {
    let router = app();
    let unknown = "00000000-0000-4000-8000-0000000000ff";
    let response = router
        .clone()
        .oneshot(get(&format!("/v1/flights/{unknown}")))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(body_json(response).await["code"], "flight_not_found");

    let response = router
        .oneshot(put_json(
            &format!("/v1/flights/{unknown}"),
            valid_create("AX999"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn update_flight_recalculates_inventory_and_rejects_infeasible_shrink() {
    let router = app();
    let flight_id = create_flight(&router, "AX900").await;

    // Grow Y 176 -> 200: pool absorbs the delta (54 -> 78), buckets untouched.
    let mut update = valid_create("AX900");
    update["total_seats"] = json!({ "Y": 200, "W": 12, "C": 12 });
    let response = router
        .clone()
        .oneshot(put_json(&format!("/v1/flights/{flight_id}"), update))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["total_seats"]["Y"], 200);

    let availability = availability_y(&router, &flight_id).await;
    assert_eq!(availability["itinerary_available"], 200);
    let y_pool = availability["legs"][0]["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["record_type"] == "pool" && r["cabin"] == "Y")
        .unwrap();
    assert_eq!(y_pool["total_capacity"], 78);

    // Shrink below the bucket sum (122) is infeasible -> 409 conflict.
    let mut shrink = valid_create("AX900");
    shrink["total_seats"] = json!({ "Y": 100, "W": 12, "C": 12 });
    let response = router
        .oneshot(put_json(&format!("/v1/flights/{flight_id}"), shrink))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(body_json(response).await["code"], "conflict");
}

#[tokio::test]
async fn equipment_swap_rejected_on_invariant_violation() {
    let router = app();
    let flight_id = create_flight(&router, "AX900").await;

    // Swap the A321neo (Y buckets sum 122) down to a 76-seat E175 layout:
    // buckets alone exceed the new Y total -> 422 with the violation list,
    // nothing modified (contract: operator must adjust buckets first). W is
    // kept at 12 and C resized to 8 — dropping W entirely would add a second
    // violation (its 6-seat bucket cannot fit a zero total), and this case
    // asserts exactly the one bucket-overflow violation.
    let response = router
        .clone()
        .oneshot(post_json(
            &format!("/v1/flights/{flight_id}/equipment-swap"),
            json!({
                "aircraft_type": "E175",
                "total_seats": { "Y": 76, "W": 12, "C": 8 },
                "reason": "aircraft rotation change"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = body_json(response).await;
    assert_eq!(body["applied"], false);
    assert_eq!(body["recalculated_flights"], 0);
    let violations = body["invariant_violations"].as_array().unwrap();
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0]["cabin"], "Y");
    assert_eq!(violations[0]["bucket_sum_plus_pool"], 176);
    assert_eq!(violations[0]["new_cabin_total"], 76);

    // The flight is unchanged after the rejected swap.
    let availability = availability_y(&router, &flight_id).await;
    assert_eq!(availability["itinerary_available"], 176);
}

#[tokio::test]
async fn equipment_swap_applied_rederives_layout() {
    let router = app();
    let flight_id = create_flight(&router, "AX900").await;

    // Feasible swap: same totals, different airframe label.
    let response = router
        .clone()
        .oneshot(post_json(
            &format!("/v1/flights/{flight_id}/equipment-swap"),
            json!({
                "aircraft_type": "A321neo-sharklets",
                "total_seats": { "Y": 176, "W": 12, "C": 12 },
                "reason": "livery refresh, same seats"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["applied"], true);
    assert_eq!(body["recalculated_flights"], 1);
    assert_eq!(body["invariant_violations"].as_array().unwrap().len(), 0);

    let response = router
        .clone()
        .oneshot(get(&format!("/v1/flights/{flight_id}")))
        .await
        .unwrap();
    let body = body_json(response).await;
    assert_eq!(body["aircraft_type"], "A321neo-sharklets");

    // Unknown flight -> 404.
    let response = router
        .oneshot(post_json(
            "/v1/flights/00000000-0000-4000-8000-0000000000ff/equipment-swap",
            json!({ "aircraft_type": "E175", "total_seats": { "Y": 76 } }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn swap_below_committed_seats_is_rejected() {
    let router = app();
    let flight_id = create_flight(&router, "AX900").await;

    // Hold 124 Y seats against the value bucket's exact typed profile:
    // bucket {refundable:false, fare_type:"value"} (70) + pool (54) = 124.
    // Q26=A compares values natively (request ⊆ bucket), so the boolean
    // `false` matches the value bucket only — the stringified "false" the API
    // accepted pre-N3b would match nothing and fail against the pool alone.
    // Committed Y = 124, above the bucket sum of 122 — exactly the state
    // where the committed-seats guard (planner rule 2) must fire.
    let response = router
        .clone()
        .oneshot(post_json(
            "/v1/holds",
            json!({
                "legs": [{
                    "flight_id": flight_id,
                    "cabin": "Y",
                    "attributes": { "refundable": false, "fare_type": "value" }
                }],
                "seats": 124
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);

    // Shrink to 123 via PUT: the bucket sum (122) still fits, but committed
    // seats (124) exceed the new total -> 409.
    let mut shrink = valid_create("AX900");
    shrink["total_seats"] = json!({ "Y": 123, "W": 12, "C": 12 });
    let response = router
        .clone()
        .oneshot(put_json(&format!("/v1/flights/{flight_id}"), shrink))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);

    // Same infeasibility through the swap endpoint -> 422.
    let response = router
        .oneshot(post_json(
            &format!("/v1/flights/{flight_id}/equipment-swap"),
            json!({ "aircraft_type": "A321neo", "total_seats": { "Y": 123, "W": 12, "C": 12 } }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = body_json(response).await;
    assert_eq!(body["applied"], false);
    assert!(body["invariant_violations"][0]["message"]
        .as_str()
        .unwrap()
        .contains("committed seats 124"));
}

#[tokio::test]
async fn demo_flights_remain_visible_through_the_list_api() {
    let router = app();
    let response = router
        .oneshot(get(
            "/v1/flights?date_from=2027-01-01&date_to=2027-01-01&limit=100",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let demo = items
        .iter()
        .find(|i| i["id"] == json!(DEMO_FLIGHT_ID.to_string()))
        .unwrap();
    assert_eq!(demo["flight_number"], "AX100");
    assert_eq!(demo["status"], "active");
    assert_eq!(demo["total_seats"]["Y"], 176);
}
