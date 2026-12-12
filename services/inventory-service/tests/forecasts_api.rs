//! Baseline forecast router tests (AC-27): leg + O&D endpoints over the
//! seeded memory backend. Mirrors `flights_api.rs` (oneshot against
//! `router(AppState::memory())`).

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use inventory_service::router;
use inventory_service::store::{AppState, DEMO_FLIGHT_ID, DEMO_FLIGHT_ID_RETURN};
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

fn delete(uri: &str) -> Request<Body> {
    Request::builder()
        .method(axum::http::Method::DELETE)
        .uri(uri)
        .body(Body::empty())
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

async fn create_flight(router: &Router, number: &str) -> String {
    let response = router
        .clone()
        .oneshot(post_json("/v1/flights", valid_create(number)))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    body_json(response).await["id"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn get_json(router: &Router, uri: &str) -> Value {
    let response = router.clone().oneshot(get(uri)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK, "GET {uri}");
    body_json(response).await
}

fn approx(value: &Value, expected: f64) {
    let actual = value.as_f64().expect("numeric");
    assert!(
        (actual - expected).abs() <= 0.001,
        "{actual} != {expected} (±0.001)"
    );
}

fn assert_invariants(items: &[Value], is_od: bool) {
    for item in items {
        assert_eq!(item["model_version"], "baseline-v1");
        let lower = item["confidence_lower"].as_f64().unwrap();
        let upper = item["confidence_upper"].as_f64().unwrap();
        assert!((0.0..=1.0).contains(&lower), "lower {lower}");
        assert!((0.0..=1.0).contains(&upper), "upper {upper}");
        assert!(lower <= upper, "{lower} <= {upper}");
        if !is_od {
            let point = item["predicted_load_factor"].as_f64().unwrap();
            assert!(
                lower <= point && point <= upper,
                "{lower} <= {point} <= {upper}"
            );
            let _ = item["predicted_bookings"].as_u64().unwrap();
        } else {
            let _ = item["predicted_pax"].as_u64().unwrap();
        }
    }
}

/// AC 1+2+16: seeded endpoints serve 6 leg + 6 O&D rows with exact Friday math.
#[tokio::test]
async fn seeded_endpoints_serve_baseline_rows() {
    let router = app();

    let page = get_json(&router, "/v1/forecasts?limit=100").await;
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 6, "2 flights × Y/W/C: {items:?}");
    assert!(page["next_cursor"].is_null());
    assert_invariants(items, false);

    let y = items
        .iter()
        .find(|i| i["flight_id"] == DEMO_FLIGHT_ID.to_string() && i["cabin"] == "Y")
        .unwrap();
    assert_eq!(y["predicted_bookings"], 167);
    approx(&y["predicted_load_factor"], 0.949);
    assert_eq!(y["forecast_date"], "2027-01-01");
    assert!(y["id"].as_str().is_some());
    assert!(y["created_at"].as_str().is_some());
    assert!(y["updated_at"].as_str().is_some());
    for cabin in ["W", "C"] {
        let row = items
            .iter()
            .find(|i| i["flight_id"] == DEMO_FLIGHT_ID.to_string() && i["cabin"] == cabin)
            .unwrap();
        assert_eq!(row["predicted_bookings"], 11, "cabin {cabin}");
        approx(&row["predicted_load_factor"], 0.917);
    }
    // Both demo flights forecast identically (same caps/date).
    assert!(items
        .iter()
        .any(|i| i["flight_id"] == DEMO_FLIGHT_ID_RETURN.to_string()
            && i["cabin"] == "Y"
            && i["predicted_bookings"] == 167));

    let od = get_json(&router, "/v1/od-forecasts?limit=100").await;
    let od_items = od["items"].as_array().unwrap();
    assert_eq!(od_items.len(), 6, "DEN-LAX + LAX-DEN, Y/W/C: {od_items:?}");
    assert!(od["next_cursor"].is_null());
    assert_invariants(od_items, true);
    let den_lax_y = od_items
        .iter()
        .find(|i| i["origin"] == "DEN" && i["destination"] == "LAX" && i["cabin"] == "Y")
        .unwrap();
    assert_eq!(den_lax_y["predicted_pax"], 167);
    assert_eq!(den_lax_y["departure_date"], "2027-01-01");
    assert!(
        den_lax_y.get("od_pair_id").is_none(),
        "contract hides pair id"
    );
    let lax_den_y = od_items
        .iter()
        .find(|i| i["origin"] == "LAX" && i["destination"] == "DEN" && i["cabin"] == "Y")
        .unwrap();
    assert_eq!(lax_den_y["predicted_pax"], 167);
}

/// AC 5+6: reset() regenerates byte-identical pages (ids included) and
/// never duplicates natural keys; fresh instances agree as well.
#[tokio::test]
async fn seeded_forecasts_are_deterministic_across_instances() {
    let state = AppState::memory();
    let router = router(state.clone());
    let first = get_json(&router, "/v1/forecasts?limit=100").await;
    let od_first = get_json(&router, "/v1/od-forecasts?limit=100").await;
    assert_eq!(first["items"].as_array().unwrap().len(), 6);
    assert_eq!(od_first["items"].as_array().unwrap().len(), 6);

    state.store.reset().await.unwrap();
    let after_reset = get_json(&router, "/v1/forecasts?limit=100").await;
    assert_eq!(first, after_reset);
    let od_after_reset = get_json(&router, "/v1/od-forecasts?limit=100").await;
    assert_eq!(od_first, od_after_reset);

    // Second reset: still exactly 6 + 6 (idempotent replace).
    state.store.reset().await.unwrap();
    let again = get_json(&router, "/v1/forecasts?limit=100").await;
    assert_eq!(first, again);
}

/// AC 7: leg flight_id filter; unknown uuid is an empty 200 page.
#[tokio::test]
async fn leg_flight_filter_and_unknown_uuid() {
    let router = app();
    let page = get_json(
        &router,
        &format!("/v1/forecasts?flight_id={DEMO_FLIGHT_ID}&limit=100"),
    )
    .await;
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert!(items
        .iter()
        .all(|i| i["flight_id"] == DEMO_FLIGHT_ID.to_string()));

    let unknown = get_json(
        &router,
        "/v1/forecasts?flight_id=00000000-0000-4000-8000-0000000000ff",
    )
    .await;
    assert_eq!(unknown["items"].as_array().unwrap().len(), 0);
    assert!(unknown["next_cursor"].is_null());
}

/// AC 8: inclusive date windows; out-of-window and reversed windows are empty.
#[tokio::test]
async fn date_filters_inclusive_and_reversed_empty() {
    let router = app();
    let page = get_json(
        &router,
        "/v1/forecasts?date_from=2027-01-01&date_to=2027-01-01&limit=100",
    )
    .await;
    assert_eq!(page["items"].as_array().unwrap().len(), 6);

    let future = get_json(
        &router,
        "/v1/forecasts?date_from=2030-01-01&date_to=2030-01-02",
    )
    .await;
    assert_eq!(future["items"].as_array().unwrap().len(), 0);
    assert!(future["next_cursor"].is_null());

    let reversed = get_json(
        &router,
        "/v1/forecasts?date_from=2027-02-01&date_to=2027-01-01",
    )
    .await;
    assert_eq!(reversed["items"].as_array().unwrap().len(), 0);

    let od = get_json(
        &router,
        "/v1/od-forecasts?date_from=2027-01-01&date_to=2027-01-01&limit=100",
    )
    .await;
    assert_eq!(od["items"].as_array().unwrap().len(), 6);
}

/// AC 9: cursor paging walks disjoint pages covering the full set.
#[tokio::test]
async fn paging_walks_full_set_without_duplicates() {
    let router = app();
    let mut seen: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let uri = match &cursor {
            Some(c) => format!("/v1/forecasts?limit=2&cursor={c}"),
            None => "/v1/forecasts?limit=2".to_string(),
        };
        let page = get_json(&router, &uri).await;
        let items = page["items"].as_array().unwrap();
        assert!(items.len() <= 2);
        for item in items {
            let id = item["id"].as_str().unwrap().to_string();
            assert!(!seen.contains(&id), "duplicate id {id}");
            seen.push(id);
        }
        match page["next_cursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => break,
        }
    }
    assert_eq!(seen.len(), 6);
}

/// AC 10: malformed flight_id / dates / cursor are 400 invalid_request.
#[tokio::test]
async fn bad_input_is_400_on_both_endpoints() {
    let router = app();
    for uri in [
        "/v1/forecasts?flight_id=not-a-uuid",
        "/v1/forecasts?date_from=2027-13-01",
        "/v1/forecasts?date_to=2027-13-01",
        "/v1/forecasts?cursor=abc",
        "/v1/forecasts?cursor=-1",
        "/v1/od-forecasts?date_from=2027-13-01",
        "/v1/od-forecasts?date_to=not-a-date",
        "/v1/od-forecasts?cursor=abc",
    ] {
        let response = router.clone().oneshot(get(uri)).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "GET {uri}");
        let body = body_json(response).await;
        assert_eq!(body["code"], "invalid_request", "GET {uri}");
        assert!(body["message"].as_str().is_some());
    }
}

/// AC 11: origin/destination filters; unknown origin is an empty 200 page.
#[tokio::test]
async fn od_origin_destination_filters() {
    let router = app();
    let page = get_json(
        &router,
        "/v1/od-forecasts?origin=DEN&destination=LAX&limit=100",
    )
    .await;
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert!(items
        .iter()
        .all(|i| i["origin"] == "DEN" && i["destination"] == "LAX"));

    let none = get_json(&router, "/v1/od-forecasts?origin=XXX").await;
    assert_eq!(none["items"].as_array().unwrap().len(), 0);
    assert!(none["next_cursor"].is_null());
}

/// AC 13+14: create generates, UPDATE capacity/date refreshes, swap refreshes.
#[tokio::test]
async fn create_update_and_swap_refresh_forecasts() {
    let router = app();
    let flight_id = create_flight(&router, "AX900").await; // 2027-03-01 Monday

    let page = get_json(
        &router,
        &format!("/v1/forecasts?flight_id={flight_id}&limit=100"),
    )
    .await;
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert!(items.iter().all(|i| i["forecast_date"] == "2027-03-01"));
    let y = items.iter().find(|i| i["cabin"] == "Y").unwrap();
    assert_eq!(y["predicted_bookings"], 141); // 176 x 0.80 (Monday)
    approx(&y["predicted_load_factor"], 0.801);

    // Failed mutation (infeasible shrink) must not change forecasts.
    let mut shrink = valid_create("AX900");
    shrink["total_seats"] = json!({ "Y": 100, "W": 12, "C": 12 });
    let response = router
        .clone()
        .oneshot(put_json(&format!("/v1/flights/{flight_id}"), shrink))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let after_fail = get_json(
        &router,
        &format!("/v1/forecasts?flight_id={flight_id}&limit=100"),
    )
    .await;
    assert_eq!(
        after_fail["items"].as_array().unwrap()[1]["predicted_bookings"],
        items[1]["predicted_bookings"]
    );

    // PUT Y=200 -> 160 bookings (200 x 0.80), load 0.8.
    let mut update = valid_create("AX900");
    update["total_seats"] = json!({ "Y": 200, "W": 12, "C": 12 });
    let response = router
        .clone()
        .oneshot(put_json(&format!("/v1/flights/{flight_id}"), update))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let page = get_json(
        &router,
        &format!("/v1/forecasts?flight_id={flight_id}&limit=100"),
    )
    .await;
    let items = page["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    let y = items.iter().find(|i| i["cabin"] == "Y").unwrap();
    assert_eq!(y["predicted_bookings"], 160);
    approx(&y["predicted_load_factor"], 0.8);

    // Moving the date moves forecast_date; the old date yields no rows.
    let mut moved = valid_create("AX900");
    moved["total_seats"] = json!({ "Y": 200, "W": 12, "C": 12 });
    moved["departure_date"] = json!("2027-03-05"); // Friday, factor 0.95
    let response = router
        .clone()
        .oneshot(put_json(&format!("/v1/flights/{flight_id}"), moved))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let page = get_json(
        &router,
        &format!("/v1/forecasts?flight_id={flight_id}&limit=100"),
    )
    .await;
    let items = page["items"].as_array().unwrap();
    assert!(items.iter().all(|i| i["forecast_date"] == "2027-03-05"));
    let y = items.iter().find(|i| i["cabin"] == "Y").unwrap();
    assert_eq!(y["predicted_bookings"], 190); // 200 x 0.95
    let old = get_json(
        &router,
        &format!("/v1/forecasts?flight_id={flight_id}&date_from=2027-03-01&date_to=2027-03-01"),
    )
    .await;
    assert_eq!(old["items"].as_array().unwrap().len(), 0);

    // Equipment swap Y=220 (Friday) -> 209 bookings.
    let response = router
        .clone()
        .oneshot(post_json(
            &format!("/v1/flights/{flight_id}/equipment-swap"),
            json!({
                "aircraft_type": "A321neo",
                "total_seats": { "Y": 220, "W": 12, "C": 12 },
                "reason": "upgauge"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let page = get_json(
        &router,
        &format!("/v1/forecasts?flight_id={flight_id}&limit=100"),
    )
    .await;
    let y = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["cabin"] == "Y")
        .unwrap()
        .clone();
    assert_eq!(y["predicted_bookings"], 209);
}

/// AC 15: write methods on forecast routes are 404/405 (no write routes) and
/// forecasts never mutate inventory availability.
#[tokio::test]
async fn forecast_routes_are_read_only_and_single_writer() {
    let router = app();

    // Availability before generation-observing reads.
    async fn availability_y(r: &Router) -> Value {
        let response = r
            .clone()
            .oneshot(post_json(
                "/v1/inventory/availability",
                json!({ "itinerary": [{ "flight_id": DEMO_FLIGHT_ID.to_string(), "cabin": "Y" }] }),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        body_json(response).await
    }
    let before = availability_y(&router).await;
    assert_eq!(before["itinerary_available"], 176);

    for uri in ["/v1/forecasts", "/v1/od-forecasts"] {
        let response = router
            .clone()
            .oneshot(post_json(uri, json!({})))
            .await
            .unwrap();
        assert!(
            [StatusCode::NOT_FOUND, StatusCode::METHOD_NOT_ALLOWED].contains(&response.status()),
            "POST {uri} -> {}",
            response.status()
        );
        let response = router
            .clone()
            .oneshot(put_json(uri, json!({})))
            .await
            .unwrap();
        assert!(
            [StatusCode::NOT_FOUND, StatusCode::METHOD_NOT_ALLOWED].contains(&response.status()),
            "PUT {uri} -> {}",
            response.status()
        );
        let response = router.clone().oneshot(delete(uri)).await.unwrap();
        assert!(
            [StatusCode::NOT_FOUND, StatusCode::METHOD_NOT_ALLOWED].contains(&response.status()),
            "DELETE {uri} -> {}",
            response.status()
        );
    }

    // Reads/generation left inventory untouched.
    let _ = get_json(&router, "/v1/forecasts?limit=100").await;
    let after = availability_y(&router).await;
    assert_eq!(after["itinerary_available"], 176);
}
