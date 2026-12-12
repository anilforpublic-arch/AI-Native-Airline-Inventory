//! Router-level tests for the O&D allocation API + constrained availability
//! (job-10 rescoped slice) against the in-memory backend.
//!
//! Acceptance coverage: create/get round-trip, list/filter/pagination,
//! create validation, duplicate-window conflict, get-unknown, update happy
//! path + conflicts, constrained availability (binds / does-not-bind /
//! expired / future / null cases / zero), `itinerary_available` unchanged,
//! and holds unaffected.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use inventory_service::router;
use inventory_service::store::{
    AppState, DEMO_ALLOCATION_ID, DEMO_FLIGHT_ID, DEMO_FLIGHT_ID_RETURN, DEMO_OD_PAIR_ID,
};
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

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
        .method(Method::GET)
        .uri(uri)
        .body(Body::empty())
        .unwrap()
}

fn post_json(uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn put_json(uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(Method::PUT)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn base_create() -> Value {
    json!({
        "od_pair_id": DEMO_OD_PAIR_ID,
        "leg_id": DEMO_FLIGHT_ID,
        "cabin": "Y",
        "allocation_limit": 5,
        "nesting_rule": { "protect": true },
        "effective_from": "2020-06-01T00:00:00Z"
    })
}

async fn create_allocation(router: &Router, body: Value) -> (StatusCode, Value) {
    let response = router
        .clone()
        .oneshot(post_json("/v1/od/allocations", body))
        .await
        .unwrap();
    let status = response.status();
    let parsed = body_json(response).await;
    (status, parsed)
}

async fn list_allocations(router: &Router, uri: &str) -> (StatusCode, Value) {
    let response = router.clone().oneshot(get(uri)).await.unwrap();
    let status = response.status();
    let parsed = body_json(response).await;
    (status, parsed)
}

async fn availability(router: &Router, itinerary: Value) -> (StatusCode, Value) {
    let response = router
        .clone()
        .oneshot(post_json(
            "/v1/inventory/availability",
            json!({ "itinerary": itinerary }),
        ))
        .await
        .unwrap();
    let status = response.status();
    let parsed = body_json(response).await;
    (status, parsed)
}

#[tokio::test]
async fn create_and_get_round_trip() {
    let router = app();
    let (status, created) = create_allocation(&router, base_create()).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(created["version"], 1);
    assert_eq!(created["od_pair_id"], DEMO_OD_PAIR_ID.to_string());
    assert_eq!(created["leg_id"], DEMO_FLIGHT_ID.to_string());
    assert_eq!(created["cabin"], "Y");
    assert_eq!(created["allocation_limit"], 5);
    assert_eq!(created["nesting_rule"], json!({"protect": true}));
    assert_eq!(created["effective_from"], "2020-06-01T00:00:00Z");
    assert!(created["effective_to"].is_null());
    assert!(created["updated_by"].is_null());

    let id = created["id"].as_str().unwrap().to_string();
    let response = router
        .clone()
        .oneshot(get(&format!("/v1/od/allocations/{id}")))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let fetched = body_json(response).await;
    assert_eq!(fetched, created);
}

#[tokio::test]
async fn list_filter_and_pagination() {
    let router = app();

    // Seeded demo allocation is listed with next_cursor null.
    let (status, page) = list_allocations(&router, "/v1/od/allocations").await;
    assert_eq!(status, StatusCode::OK);
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], DEMO_ALLOCATION_ID.to_string());
    assert_eq!(items[0]["allocation_limit"], 10);
    assert!(page["next_cursor"].is_null());

    // Filter by demo pair returns only that pair's rows.
    let (status, page) = list_allocations(
        &router,
        &format!("/v1/od/allocations?od_pair_id={DEMO_OD_PAIR_ID}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["items"].as_array().unwrap().len(), 1);

    // Unknown pair filter -> empty page, 200.
    let random_pair = Uuid::new_v4();
    let (status, page) = list_allocations(
        &router,
        &format!("/v1/od/allocations?od_pair_id={random_pair}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["items"].as_array().unwrap().len(), 0);
    assert!(page["next_cursor"].is_null());

    // Create two more rows (distinct effective_from) for paging.
    let mut second = base_create();
    second["effective_from"] = json!("2020-07-01T00:00:00Z");
    let (status, _) = create_allocation(&router, second).await;
    assert_eq!(status, StatusCode::CREATED);
    let mut third = base_create();
    third["effective_from"] = json!("2020-08-01T00:00:00Z");
    let (status, _) = create_allocation(&router, third).await;
    assert_eq!(status, StatusCode::CREATED);

    // Page with limit=1 following next_cursor: every row once, in
    // effective_from order, ending with next_cursor null.
    let mut seen: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let uri = match &cursor {
            Some(c) => format!("/v1/od/allocations?limit=1&cursor={c}"),
            None => "/v1/od/allocations?limit=1".to_string(),
        };
        let (status, page) = list_allocations(&router, &uri).await;
        assert_eq!(status, StatusCode::OK);
        let items = page["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        seen.push(items[0]["effective_from"].as_str().unwrap().to_string());
        match page["next_cursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => break,
        }
    }
    assert_eq!(
        seen,
        vec![
            "2020-01-01T00:00:00Z".to_string(),
            "2020-07-01T00:00:00Z".to_string(),
            "2020-08-01T00:00:00Z".to_string(),
        ]
    );

    // Non-numeric cursor -> 400 invalid_request.
    let (status, body) = list_allocations(&router, "/v1/od/allocations?cursor=abc").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "invalid_request");
}

#[tokio::test]
async fn create_validation_errors_leave_list_unchanged() {
    let router = app();
    let (_, before) = list_allocations(&router, "/v1/od/allocations").await;
    let before_len = before["items"].as_array().unwrap().len();

    // Unknown od_pair_id -> 400 unknown_od_pair.
    let mut bad = base_create();
    bad["od_pair_id"] = json!(Uuid::new_v4().to_string());
    let (status, body) = create_allocation(&router, bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "unknown_od_pair");

    // Unknown leg_id -> 400 invalid_request.
    let mut bad = base_create();
    bad["leg_id"] = json!(Uuid::new_v4().to_string());
    let (status, body) = create_allocation(&router, bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "invalid_request");

    // Negative allocation_limit -> 400.
    let mut bad = base_create();
    bad["allocation_limit"] = json!(-1);
    let (status, _) = create_allocation(&router, bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Empty cabin -> 400.
    let mut bad = base_create();
    bad["cabin"] = json!("");
    let (status, _) = create_allocation(&router, bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // nesting_rule as array -> 400.
    let mut bad = base_create();
    bad["nesting_rule"] = json!([1, 2]);
    let (status, _) = create_allocation(&router, bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // nesting_rule as string -> 400.
    let mut bad = base_create();
    bad["nesting_rule"] = json!("protect");
    let (status, _) = create_allocation(&router, bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Malformed effective_from -> 400 with {code, message} body.
    let mut bad = base_create();
    bad["effective_from"] = json!("not-a-date");
    let (status, body) = create_allocation(&router, bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "invalid_request");
    assert!(body["message"].is_string());

    let (_, after) = list_allocations(&router, "/v1/od/allocations").await;
    assert_eq!(after["items"].as_array().unwrap().len(), before_len);
}

#[tokio::test]
async fn duplicate_window_is_409() {
    let router = app();
    let (status, created) = create_allocation(&router, base_create()).await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["id"].as_str().unwrap().to_string();

    let (status, body) = create_allocation(&router, base_create()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "conflict");

    // First row unchanged.
    let response = router
        .clone()
        .oneshot(get(&format!("/v1/od/allocations/{id}")))
        .await
        .unwrap();
    assert_eq!(body_json(response).await, created);
}

#[tokio::test]
async fn get_unknown_allocation_is_404() {
    let router = app();
    let unknown = Uuid::new_v4();
    let response = router
        .clone()
        .oneshot(get(&format!("/v1/od/allocations/{unknown}")))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(body_json(response).await["code"], "allocation_not_found");
}

#[tokio::test]
async fn update_happy_path_and_omission_semantics() {
    let router = app();
    let (status, created) = create_allocation(&router, base_create()).await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["id"].as_str().unwrap().to_string();

    // Change limit, nesting_rule and effective_to; version 1 -> 2.
    let response = router
        .clone()
        .oneshot(put_json(
            &format!("/v1/od/allocations/{id}"),
            json!({
                "allocation_limit": 42,
                "nesting_rule": { "protect": false },
                "effective_to": "2028-01-01T00:00:00Z",
                "version": 1
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let updated = body_json(response).await;
    assert_eq!(updated["allocation_limit"], 42);
    assert_eq!(updated["nesting_rule"], json!({"protect": false}));
    assert_eq!(updated["effective_to"], "2028-01-01T00:00:00Z");
    assert_eq!(updated["version"], 2);

    // GET reflects the new values.
    let response = router
        .clone()
        .oneshot(get(&format!("/v1/od/allocations/{id}")))
        .await
        .unwrap();
    assert_eq!(body_json(response).await, updated);

    // Omitting nesting_rule/effective_from retains stored values.
    let response = router
        .clone()
        .oneshot(put_json(
            &format!("/v1/od/allocations/{id}"),
            json!({ "allocation_limit": 43, "version": 2 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let retained = body_json(response).await;
    assert_eq!(retained["nesting_rule"], json!({"protect": false}));
    assert_eq!(retained["effective_from"], "2020-06-01T00:00:00Z");
    assert_eq!(retained["version"], 3);

    // Explicit null clears effective_to.
    let response = router
        .oneshot(put_json(
            &format!("/v1/od/allocations/{id}"),
            json!({ "effective_to": null, "version": 3 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cleared = body_json(response).await;
    assert!(cleared["effective_to"].is_null());
    assert_eq!(cleared["version"], 4);
}

#[tokio::test]
async fn update_conflicts_and_validation() {
    let router = app();
    let (status, created) = create_allocation(&router, base_create()).await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["id"].as_str().unwrap().to_string();

    // Stale version -> 409, stored row unchanged.
    let response = router
        .clone()
        .oneshot(put_json(
            &format!("/v1/od/allocations/{id}"),
            json!({ "allocation_limit": 999, "version": 99 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(body_json(response).await["code"], "conflict");
    let response = router
        .clone()
        .oneshot(get(&format!("/v1/od/allocations/{id}")))
        .await
        .unwrap();
    assert_eq!(body_json(response).await, created);

    // Missing version -> 400 invalid_request.
    let response = router
        .clone()
        .oneshot(put_json(
            &format!("/v1/od/allocations/{id}"),
            json!({ "allocation_limit": 42 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["code"], "invalid_request");

    // Unknown allocation id -> 404 allocation_not_found.
    let unknown = Uuid::new_v4();
    let response = router
        .clone()
        .oneshot(put_json(
            &format!("/v1/od/allocations/{unknown}"),
            json!({ "allocation_limit": 42, "version": 1 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(body_json(response).await["code"], "allocation_not_found");

    // Unknown referenced pair -> 400 unknown_od_pair.
    let response = router
        .clone()
        .oneshot(put_json(
            &format!("/v1/od/allocations/{id}"),
            json!({ "od_pair_id": Uuid::new_v4(), "version": 1 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["code"], "unknown_od_pair");

    // Unknown referenced leg -> 400 invalid_request.
    let response = router
        .oneshot(put_json(
            &format!("/v1/od/allocations/{id}"),
            json!({ "leg_id": Uuid::new_v4(), "version": 1 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["code"], "invalid_request");
}

#[tokio::test]
async fn update_validation_negative_allocation_limit() {
    let router = app();
    let (status, created) = create_allocation(&router, base_create()).await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["id"].as_str().unwrap().to_string();

    // PUT with negative allocation_limit -> 400 invalid_request (same as create).
    let response = router
        .clone()
        .oneshot(put_json(
            &format!("/v1/od/allocations/{id}"),
            json!({ "allocation_limit": -1, "version": 1 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["code"], "invalid_request");

    // Stored row unchanged.
    let response = router
        .clone()
        .oneshot(get(&format!("/v1/od/allocations/{id}")))
        .await
        .unwrap();
    assert_eq!(body_json(response).await, created);
}

#[tokio::test]
async fn create_validation_over_range_allocation_limit() {
    let router = app();

    // POST with allocation_limit > i32::MAX -> 400 invalid_request.
    let mut bad = base_create();
    bad["allocation_limit"] = json!((i32::MAX as i64) + 1000);
    let (status, body) = create_allocation(&router, bad).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "invalid_request");

    // List unchanged.
    let (_, after) = list_allocations(&router, "/v1/od/allocations").await;
    assert_eq!(after["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn update_validation_over_range_allocation_limit() {
    let router = app();
    let (status, created) = create_allocation(&router, base_create()).await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["id"].as_str().unwrap().to_string();

    // PUT with allocation_limit > i32::MAX -> 400 invalid_request.
    let response = router
        .clone()
        .oneshot(put_json(
            &format!("/v1/od/allocations/{id}"),
            json!({ "allocation_limit": (i32::MAX as i64) + 1000, "version": 1 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(response).await["code"], "invalid_request");

    // Stored row unchanged.
    let response = router
        .clone()
        .oneshot(get(&format!("/v1/od/allocations/{id}")))
        .await
        .unwrap();
    assert_eq!(body_json(response).await, created);
}

#[tokio::test]
async fn constrained_availability_limit_binds() {
    let router = app();

    // Demo allocation (limit 10, in effect) binds against sellable 176.
    let (status, body) = availability(
        &router,
        json!([{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y", "od_pair_id": DEMO_OD_PAIR_ID }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["legs"][0]["od_constrained_available"], 10);

    // A later in-effect allocation with limit 5 wins.
    let mut later = base_create();
    later["effective_from"] = json!("2021-01-01T00:00:00Z");
    let (status, _) = create_allocation(&router, later).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = availability(
        &router,
        json!([{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y", "od_pair_id": DEMO_OD_PAIR_ID }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["legs"][0]["od_constrained_available"], 5);
}

#[tokio::test]
async fn constrained_availability_limit_does_not_bind() {
    let router = app();
    let mut wide = base_create();
    wide["allocation_limit"] = json!(500);
    wide["effective_from"] = json!("2021-01-01T00:00:00Z");
    let (status, _) = create_allocation(&router, wide).await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = availability(
        &router,
        json!([{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y", "od_pair_id": DEMO_OD_PAIR_ID }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["legs"][0]["od_constrained_available"], 176);
}

#[tokio::test]
async fn constrained_availability_expired_and_future_ignored() {
    let router = app();

    // Only an expired allocation for a distinct triple (W cabin): sellable
    // is returned (12), not the expired limit.
    let mut expired = base_create();
    expired["cabin"] = json!("W");
    expired["allocation_limit"] = json!(1);
    expired["effective_from"] = json!("2019-01-01T00:00:00Z");
    expired["effective_to"] = json!("2020-01-01T00:00:00Z");
    let (status, _) = create_allocation(&router, expired).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = availability(
        &router,
        json!([{ "flight_id": DEMO_FLIGHT_ID, "cabin": "W", "od_pair_id": DEMO_OD_PAIR_ID }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["legs"][0]["od_constrained_available"], 12);

    // Only a future allocation for the same W triple: still sellable.
    let mut future = base_create();
    future["cabin"] = json!("W");
    future["allocation_limit"] = json!(1);
    future["effective_from"] = json!("2999-01-01T00:00:00Z");
    let (status, _) = create_allocation(&router, future).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = availability(
        &router,
        json!([{ "flight_id": DEMO_FLIGHT_ID, "cabin": "W", "od_pair_id": DEMO_OD_PAIR_ID }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["legs"][0]["od_constrained_available"], 12);
}

#[tokio::test]
async fn constrained_availability_null_cases_and_zero() {
    let router = app();

    // No od_pair_id -> null.
    let (status, body) = availability(
        &router,
        json!([{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y" }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["legs"][0]["od_constrained_available"].is_null());

    // od_pair_id without cabin -> null.
    let (status, body) = availability(
        &router,
        json!([{ "flight_id": DEMO_FLIGHT_ID, "od_pair_id": DEMO_OD_PAIR_ID }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["legs"][0]["od_constrained_available"].is_null());

    // Two-leg itinerary, only first leg names a pair: second is null.
    let (status, body) = availability(
        &router,
        json!([
            { "flight_id": DEMO_FLIGHT_ID, "cabin": "Y", "od_pair_id": DEMO_OD_PAIR_ID },
            { "flight_id": DEMO_FLIGHT_ID_RETURN, "cabin": "Y" }
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["legs"][0]["od_constrained_available"], 10);
    assert!(body["legs"][1]["od_constrained_available"].is_null());

    // In-effect limit 0 -> 0 (present, not null).
    let mut zero = base_create();
    zero["allocation_limit"] = json!(0);
    zero["effective_from"] = json!("2022-01-01T00:00:00Z");
    let (status, _) = create_allocation(&router, zero).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, body) = availability(
        &router,
        json!([{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y", "od_pair_id": DEMO_OD_PAIR_ID }]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["legs"][0]["od_constrained_available"], 0);
}

#[tokio::test]
async fn availability_pair_and_cabin_errors() {
    let router = app();

    // Unknown od_pair_id with cabin -> 400 unknown_od_pair.
    let unknown_pair = Uuid::new_v4();
    let (status, body) = availability(
        &router,
        json!([{ "flight_id": DEMO_FLIGHT_ID, "cabin": "Y", "od_pair_id": unknown_pair }]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "unknown_od_pair");

    // Unknown flight still -> 404 flight_not_found.
    let unknown_flight = Uuid::new_v4();
    let (status, body) = availability(
        &router,
        json!([{ "flight_id": unknown_flight, "cabin": "Y" }]),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "flight_not_found");

    // Unknown cabin still -> 400 unknown_cabin.
    let (status, body) = availability(
        &router,
        json!([{ "flight_id": DEMO_FLIGHT_ID, "cabin": "F" }]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "unknown_cabin");
}

#[tokio::test]
async fn itinerary_available_unchanged_by_constraints() {
    let router = app();
    let mut tight = base_create();
    tight["effective_from"] = json!("2021-01-01T00:00:00Z");
    let (status, _) = create_allocation(&router, tight).await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = availability(
        &router,
        json!([
            { "flight_id": DEMO_FLIGHT_ID, "cabin": "Y", "od_pair_id": DEMO_OD_PAIR_ID },
            { "flight_id": DEMO_FLIGHT_ID_RETURN, "cabin": "Y" }
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["legs"][0]["od_constrained_available"], 5);
    // Minimum of unconstrained leg availability — unchanged in this slice.
    assert_eq!(body["itinerary_available"], 176);
}

#[tokio::test]
async fn holds_unaffected_by_allocation_limits() {
    let router = app();
    let mut tight = base_create();
    tight["allocation_limit"] = json!(1);
    tight["effective_from"] = json!("2021-01-01T00:00:00Z");
    let (status, _) = create_allocation(&router, tight).await;
    assert_eq!(status, StatusCode::CREATED);

    // 5 seats on a leg/cabin with an in-effect limit of 1 still holds (201):
    // limits never gate holds in this slice.
    let response = router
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
}
