//! N3e router-level tests for attribute inheritance (FR-PRT-09) and
//! attribute compatibility (FR-PRT-10), DD-03 — against the in-memory
//! backend, the same happy paths / boundary and error cases the Playwright
//! suite (N15) will exercise against the running Postgres-backed service.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use product_service::router;
use product_service::store::AppState;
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

/// Create a product through the catalog API and return its id.
async fn create_product(router: &Router, body: Value) -> String {
    let response = router
        .clone()
        .oneshot(post_json("/v1/products", body))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    body_json(response).await["id"]
        .as_str()
        .unwrap()
        .to_string()
}

async fn create_override(router: &Router, body: Value) -> Value {
    let response = router
        .clone()
        .oneshot(post_json("/v1/attribute-overrides", body))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    body_json(response).await
}

#[tokio::test]
async fn override_crud_and_conflicts() {
    let router = app();

    // Network-scope create.
    let created = create_override(
        &router,
        json!({
            "scope_type": "network",
            "attribute_name": "fare_type",
            "attribute_value": "value"
        }),
    )
    .await;
    assert_eq!(created["version"], 1);
    assert_eq!(created["is_active"], true);
    assert_eq!(created["precedence"], 0);
    assert_eq!(created["scope_type"], "network");
    let override_id = created["id"].as_str().unwrap().to_string();

    // Duplicate active override for the same scope + attribute -> 409.
    let response = router
        .clone()
        .oneshot(post_json(
            "/v1/attribute-overrides",
            json!({
                "scope_type": "network",
                "attribute_name": "fare_type",
                "attribute_value": "flex"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        body_json(response).await["code"],
        "attribute_override_exists"
    );

    // Route-scope create with a typed boolean value.
    create_override(
        &router,
        json!({
            "scope_type": "route",
            "route_id": "DXB-BKK",
            "attribute_name": "refundable",
            "attribute_value": true
        }),
    )
    .await;

    // List filters.
    let response = router
        .clone()
        .oneshot(get("/v1/attribute-overrides?scope_type=network"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let network = body_json(response).await;
    assert_eq!(network.as_array().unwrap().len(), 1);

    let response = router
        .clone()
        .oneshot(get("/v1/attribute-overrides?route_id=DXB-BKK"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let route_rows = body_json(response).await;
    assert_eq!(route_rows.as_array().unwrap().len(), 1);
    // Typed boolean survives the round trip (Q26=A: no string coercion).
    assert_eq!(route_rows[0]["attribute_value"], json!(true));

    // Update: new value under the correct version.
    let response = router
        .clone()
        .oneshot(put_json(
            &format!("/v1/attribute-overrides/{override_id}"),
            json!({ "attribute_value": "flex", "version": 1 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let updated = body_json(response).await;
    assert_eq!(updated["version"], 2);
    assert_eq!(updated["attribute_value"], "flex");

    // Stale version -> 409.
    let response = router
        .clone()
        .oneshot(put_json(
            &format!("/v1/attribute-overrides/{override_id}"),
            json!({ "attribute_value": "premium", "version": 1 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(body_json(response).await["code"], "version_conflict");

    // Deactivate, then the same scope+attribute can be created again (the
    // unique index is partial: inactive rows do not block).
    let response = router
        .clone()
        .oneshot(put_json(
            &format!("/v1/attribute-overrides/{override_id}"),
            json!({ "is_active": false, "version": 2 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["is_active"], false);

    let recreated = create_override(
        &router,
        json!({
            "scope_type": "network",
            "attribute_name": "fare_type",
            "attribute_value": "value"
        }),
    )
    .await;
    let recreated_id = recreated["id"].as_str().unwrap().to_string();

    // Delete + not-found paths.
    let response = router
        .clone()
        .oneshot(delete(&format!("/v1/attribute-overrides/{recreated_id}")))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);

    let response = router
        .clone()
        .oneshot(put_json(
            &format!("/v1/attribute-overrides/{recreated_id}"),
            json!({ "version": 1 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        body_json(response).await["code"],
        "attribute_override_not_found"
    );

    let response = router
        .clone()
        .oneshot(delete(&format!("/v1/attribute-overrides/{recreated_id}")))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn override_scope_shape_is_validated() {
    let router = app();
    let flight_id = Uuid::new_v4();

    // Each scope type requires exactly its own reference (mirrors the DB
    // CHECK): wrong shape is a 400, not a constraint violation.
    let bad_requests = [
        json!({ "scope_type": "network", "route_id": "DXB-BKK", "attribute_name": "a", "attribute_value": 1 }),
        json!({ "scope_type": "network", "flight_id": flight_id, "attribute_name": "a", "attribute_value": 1 }),
        json!({ "scope_type": "route", "attribute_name": "a", "attribute_value": 1 }),
        json!({ "scope_type": "route", "route_id": "DXB-BKK", "flight_id": flight_id, "attribute_name": "a", "attribute_value": 1 }),
        json!({ "scope_type": "flight", "flight_id": flight_id, "route_id": "DXB-BKK", "attribute_name": "a", "attribute_value": 1 }),
        json!({ "scope_type": "network", "attribute_name": "  ", "attribute_value": 1 }),
    ];
    for body in bad_requests {
        let response = router
            .clone()
            .oneshot(post_json("/v1/attribute-overrides", body.clone()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "body: {body:?}");
        assert_eq!(body_json(response).await["code"], "validation_error");
    }

    // Correct flight scope (the in-memory backend has no flights FK).
    create_override(
        &router,
        json!({
            "scope_type": "flight",
            "flight_id": flight_id,
            "attribute_name": "boarding_priority",
            "attribute_value": "priority"
        }),
    )
    .await;

    // Resolve without any scope reference -> 400.
    let response = router
        .clone()
        .oneshot(get("/v1/attribute-overrides/resolve"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn resolve_merges_network_route_flight() {
    let router = app();
    let flight_id = Uuid::new_v4();
    let route = "DXB-BKK";

    // Network defaults.
    for (name, value) in [
        ("fare_type", json!("value")),
        ("refundable", json!(true)),
        ("changeable", json!(true)),
    ] {
        create_override(
            &router,
            json!({ "scope_type": "network", "attribute_name": name, "attribute_value": value }),
        )
        .await;
    }
    // Route overrides the network fare_type only.
    create_override(
        &router,
        json!({
            "scope_type": "route",
            "route_id": route,
            "attribute_name": "fare_type",
            "attribute_value": "flex"
        }),
    )
    .await;
    // Flight overrides the network refundable; adds a flight-only attribute.
    create_override(
        &router,
        json!({
            "scope_type": "flight",
            "flight_id": flight_id,
            "attribute_name": "refundable",
            "attribute_value": false
        }),
    )
    .await;
    create_override(
        &router,
        json!({
            "scope_type": "flight",
            "flight_id": flight_id,
            "attribute_name": "boarding",
            "attribute_value": "priority"
        }),
    )
    .await;

    // Full context: flight ← route ← network merge.
    let response = router
        .clone()
        .oneshot(get(&format!(
            "/v1/attribute-overrides/resolve?flight_id={flight_id}&route_id={route}"
        )))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let resolved = body_json(response).await;
    assert_eq!(resolved["attributes"]["fare_type"], json!("flex")); // route > network
    assert_eq!(resolved["attributes"]["refundable"], json!(false)); // flight > network
    assert_eq!(resolved["attributes"]["changeable"], json!(true)); // network passthrough
    assert_eq!(resolved["attributes"]["boarding"], json!("priority")); // flight-only
                                                                       // Provenance for the FR-PRT-13 inheritance display.
    let provenance: Vec<(String, String)> = resolved["provenance"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["attribute_name"].as_str().unwrap().to_string(),
                p["scope_type"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert!(provenance.contains(&("fare_type".to_string(), "route".to_string())));
    assert!(provenance.contains(&("refundable".to_string(), "flight".to_string())));
    assert!(provenance.contains(&("changeable".to_string(), "network".to_string())));
    assert!(provenance.contains(&("boarding".to_string(), "flight".to_string())));

    // Route-only context: flight-scope rows do not participate.
    let response = router
        .clone()
        .oneshot(get(&format!(
            "/v1/attribute-overrides/resolve?route_id={route}"
        )))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let resolved = body_json(response).await;
    assert_eq!(resolved["attributes"]["fare_type"], json!("flex"));
    assert_eq!(resolved["attributes"]["refundable"], json!(true)); // network default
    assert!(resolved["attributes"].get("boarding").is_none());

    // Typed values survive the merge untouched (Q26=A): a boolean override
    // and a string override for the same attribute stay distinct types.
    let flight2 = Uuid::new_v4();
    create_override(
        &router,
        json!({ "scope_type": "network", "attribute_name": "flag", "attribute_value": false }),
    )
    .await;
    create_override(
        &router,
        json!({
            "scope_type": "flight",
            "flight_id": flight2,
            "attribute_name": "flag",
            "attribute_value": "false"
        }),
    )
    .await;
    let response = router
        .clone()
        .oneshot(get(&format!(
            "/v1/attribute-overrides/resolve?flight_id={flight2}"
        )))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let resolved = body_json(response).await;
    assert_eq!(resolved["attributes"]["flag"], json!("false")); // string, not boolean
}

#[tokio::test]
async fn compatibility_check_enforces_the_matrix() {
    let router = app();
    let run = Uuid::new_v4();

    // Fare carrying fare_type="value" + a non-refundable flag.
    let fare = create_product(
        &router,
        json!({
            "code": format!("CONF-VALUE-{run}"),
            "name": "Value Fare",
            "category": "fare",
            "attributes": { "fare_type": "value", "refundable": false },
            "base_price": 99.0,
            "currency": "USD"
        }),
    )
    .await;
    // Fare carrying fare_type="flex" (no matching rule below -> unconstrained).
    let fare_flex = create_product(
        &router,
        json!({
            "code": format!("CONF-FLEX-{run}"),
            "name": "Flex Fare",
            "category": "fare",
            "attributes": { "fare_type": "flex", "refundable": true },
            "base_price": 299.0,
            "currency": "USD"
        }),
    )
    .await;
    let bag = create_product(
        &router,
        json!({
            "code": format!("CONF-BAG-{run}"),
            "name": "Checked Bag",
            "category": "ancillary",
            "attributes": {},
            "base_price": 35.0,
            "currency": "USD",
            "capacity_cap": 40
        }),
    )
    .await;
    let lounge = create_product(
        &router,
        json!({
            "code": format!("CONF-LOUNGE-{run}"),
            "name": "Lounge Access",
            "category": "service",
            "attributes": {},
            "base_price": 75.0,
            "currency": "USD",
            "capacity_cap": 10
        }),
    )
    .await;

    // Rule: value fares may attach ancillaries (bag allowed by category AND
    // code); everything else (e.g. the lounge service) is excluded.
    let response = router
        .clone()
        .oneshot(post_json(
            "/v1/attribute-compatibility",
            json!({
                "product_id": fare,
                "attribute_name": "fare_type",
                "attribute_value": "value",
                "allowed_categories": ["ancillary"],
                "allowed_product_codes": [format!("CONF-BAG-{run}")]
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let rule = body_json(response).await;
    let rule_id = rule["id"].as_str().unwrap().to_string();
    assert_eq!(rule["version"], 1);

    // Duplicate active rule for the same product × attribute × value -> 409.
    let response = router
        .clone()
        .oneshot(post_json(
            "/v1/attribute-compatibility",
            json!({
                "product_id": fare,
                "attribute_name": "fare_type",
                "attribute_value": "value",
                "allowed_categories": ["service"]
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        body_json(response).await["code"],
        "compatibility_rule_exists"
    );

    // Ancillary candidate -> allowed by category and code.
    let response = router
        .clone()
        .oneshot(post_json(
            "/v1/attribute-compatibility/check",
            json!({ "product_id": fare, "candidate_product_id": bag }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let verdict = body_json(response).await;
    assert_eq!(verdict["allowed"], true);
    assert_eq!(verdict["matching_rules"].as_array().unwrap().len(), 1);

    // Lounge (service category, code not listed) -> denied with a reason.
    let response = router
        .clone()
        .oneshot(post_json(
            "/v1/attribute-compatibility/check",
            json!({ "product_id": fare, "candidate_product_id": lounge }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let verdict = body_json(response).await;
    assert_eq!(verdict["allowed"], false);
    assert!(verdict["reason"]
        .as_str()
        .unwrap()
        .contains("not permitted"));

    // A fare with no matching rule is unconstrained (open world).
    let response = router
        .clone()
        .oneshot(post_json(
            "/v1/attribute-compatibility/check",
            json!({ "product_id": fare_flex, "candidate_product_id": lounge }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let verdict = body_json(response).await;
    assert_eq!(verdict["allowed"], true);
    assert_eq!(verdict["matching_rules"].as_array().unwrap().len(), 0);

    // Typed comparison (Q26=A regression): a rule keyed on the STRING
    // "false" never fires against a boolean false attribute.
    let response = router
        .clone()
        .oneshot(post_json(
            "/v1/attribute-compatibility",
            json!({
                "product_id": fare,
                "attribute_name": "refundable",
                "attribute_value": "false",
                "allowed_categories": ["service"]
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let string_rule = body_json(response).await;
    let string_rule_id = string_rule["id"].as_str().unwrap().to_string();
    let response = router
        .clone()
        .oneshot(post_json(
            "/v1/attribute-compatibility/check",
            json!({ "product_id": fare, "candidate_product_id": lounge }),
        ))
        .await
        .unwrap();
    let verdict = body_json(response).await;
    // The boolean-false fare attribute does not match the string-"false"
    // rule, so only the fare_type rule constrains — and it excludes the
    // lounge: still denied, but by the fare_type rule, not the refundable one.
    assert_eq!(verdict["allowed"], false);
    assert_eq!(verdict["matching_rules"].as_array().unwrap().len(), 1);
    assert_eq!(
        verdict["matching_rules"][0]["attribute_name"],
        json!("fare_type")
    );

    // Update widens the fare_type rule to services too -> lounge allowed.
    let response = router
        .clone()
        .oneshot(put_json(
            &format!("/v1/attribute-compatibility/{rule_id}"),
            json!({ "allowed_categories": ["ancillary", "service"], "version": 1 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["version"], 2);

    let response = router
        .clone()
        .oneshot(post_json(
            "/v1/attribute-compatibility/check",
            json!({ "product_id": fare, "candidate_product_id": lounge }),
        ))
        .await
        .unwrap();
    let verdict = body_json(response).await;
    assert_eq!(verdict["allowed"], true);

    // Stale version -> 409.
    let response = router
        .clone()
        .oneshot(put_json(
            &format!("/v1/attribute-compatibility/{rule_id}"),
            json!({ "allowed_categories": ["ancillary"], "version": 1 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(body_json(response).await["code"], "version_conflict");

    // Unknown category in the allow-list -> 400.
    let response = router
        .clone()
        .oneshot(put_json(
            &format!("/v1/attribute-compatibility/{rule_id}"),
            json!({ "allowed_categories": ["ancillary", "hotel"], "version": 2 }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // Unknown product references -> 404 (rule creation and check).
    let response = router
        .clone()
        .oneshot(post_json(
            "/v1/attribute-compatibility",
            json!({
                "product_id": Uuid::new_v4(),
                "attribute_name": "fare_type",
                "attribute_value": "value"
            }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let response = router
        .clone()
        .oneshot(post_json(
            "/v1/attribute-compatibility/check",
            json!({ "product_id": fare, "candidate_product_id": Uuid::new_v4() }),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(body_json(response).await["code"], "product_not_found");

    // List filtered by product.
    let response = router
        .clone()
        .oneshot(get(&format!(
            "/v1/attribute-compatibility?product_id={fare}"
        )))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let rows = body_json(response).await;
    assert_eq!(rows.as_array().unwrap().len(), 2); // fare_type + refundable rules

    // Delete the string rule; the fare_type rule remains.
    let response = router
        .clone()
        .oneshot(delete(&format!(
            "/v1/attribute-compatibility/{string_rule_id}"
        )))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let response = router
        .clone()
        .oneshot(delete(&format!(
            "/v1/attribute-compatibility/{string_rule_id}"
        )))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        body_json(response).await["code"],
        "compatibility_rule_not_found"
    );

    // Deleting the last rule lifts the constraint (open world again).
    let response = router
        .clone()
        .oneshot(delete(&format!("/v1/attribute-compatibility/{rule_id}")))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let response = router
        .clone()
        .oneshot(post_json(
            "/v1/attribute-compatibility/check",
            json!({ "product_id": fare, "candidate_product_id": lounge }),
        ))
        .await
        .unwrap();
    let verdict = body_json(response).await;
    assert_eq!(verdict["allowed"], true);
}
