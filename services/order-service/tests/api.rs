use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use order_service::router;
use order_service::store::AppState;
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

fn post_json(uri: &str, body: Value) -> Request<Body> {
    Request::post(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// Owner customer_id used by `order_payload()`.
const CUSTOMER_ID: &str = "00000000-0000-4000-8000-000000000020";
/// A different customer who does not own the order.
const OTHER_CUSTOMER_ID: &str = "00000000-0000-4000-8000-000000000021";

fn order_payload() -> Value {
    json!({
        "order_id": "ORD-1001",
        "offer_id": "00000000-0000-4000-8000-00000000f101",
        "hold_id": "00000000-0000-4000-8000-000000000001",
        "itinerary_legs": [
            {
                "flight_id": "00000000-0000-4000-8000-000000000010",
                "flight_number": "AX101",
                "departure_date": "2026-12-15T08:00:00Z",
                "origin": "DEN",
                "destination": "ORD",
                "cabin": "Y",
                "attribute_combination": {},
                "seat_hold_id": null
            }
        ],
        "customer_id": "00000000-0000-4000-8000-000000000020",
        "total_amount": 184.00,
        "currency": "USD",
        "passengers": [
            {
                "first_name": "Jane",
                "last_name": "Doe",
                "date_of_birth": "1985-03-12",
                "document_type": "passport",
                "document_number": "P12345678",
                "nationality": "US",
                "loyalty_number": null,
                "loyalty_tier": null
            }
        ],
        "order_items": [
            {
                "item_type": "flight",
                "product_id": "00000000-0000-4000-8000-00000000f101",
                "description": "Economy Value fare DEN-ORD",
                "unit_amount": 149.00,
                "quantity": 1,
                "amount": 149.00,
                "currency": "USD",
                "metadata": {}
            },
            {
                "item_type": "ancillary",
                "product_id": "00000000-0000-4000-8000-00000000b001",
                "description": "Checked Bag",
                "unit_amount": 35.00,
                "quantity": 1,
                "amount": 35.00,
                "currency": "USD",
                "metadata": {}
            }
        ],
        "order_offers": [
            {
                "offer_id": "00000000-0000-4000-8000-00000000f101",
                "amount": 184.00,
                "currency": "USD"
            }
        ]
    })
}

#[tokio::test]
async fn create_order_persists_and_returns_line_items() {
    let app = app();
    let response = app
        .clone()
        .oneshot(post_json("/v1/orders", order_payload()))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    assert_eq!(body["order_id"], "ORD-1001");
    assert_eq!(body["status"], "created");
    assert_eq!(body["version"], 1);

    let items = body["order_items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["item_type"], "flight");
    assert_eq!(items[0]["amount"], 149.00);
    assert_eq!(items[1]["item_type"], "ancillary");
    assert_eq!(items[1]["amount"], 35.00);

    let offers = body["order_offers"].as_array().unwrap();
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0]["amount"], 184.00);
}

#[tokio::test]
async fn get_order_returns_persisted_line_items() {
    let app = app();

    // Create the order
    let create_res = app
        .clone()
        .oneshot(post_json("/v1/orders", order_payload()))
        .await
        .unwrap();
    assert_eq!(create_res.status(), StatusCode::CREATED);
    let create_body = body_json(create_res).await;
    let order_id = create_body["id"].as_str().unwrap();

    // Get the order
    let response = app
        .clone()
        .oneshot(
            Request::get(&format!("/v1/orders/{order_id}"))
                .header("content-type", "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["id"], order_id);

    let items = body["order_items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["item_type"], "flight");

    let offers = body["order_offers"].as_array().unwrap();
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0]["amount"], 184.00);
}

#[tokio::test]
async fn cancel_transitions_created_to_cancelled() {
    let app = app();

    let create_res = app
        .clone()
        .oneshot(post_json("/v1/orders", order_payload()))
        .await
        .unwrap();
    assert_eq!(create_res.status(), StatusCode::CREATED);
    let create_body = body_json(create_res).await;
    let order_id = create_body["id"].as_str().unwrap();
    let version = create_body["version"].as_i64().unwrap();

    let response = app
        .clone()
        .oneshot(
            Request::post(&format!("/v1/orders/{order_id}/cancel"))
                .header("content-type", "application/json")
                .header("x-customer-id", CUSTOMER_ID)
                .body(Body::from(
                    json!({ "order_id": order_id, "reason": "customer request", "version": version })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["new_status"], "cancelled");
    assert_eq!(body["order_id"], order_id);
}

#[tokio::test]
async fn refund_transitions_created_to_refunded() {
    let app = app();

    let create_res = app
        .clone()
        .oneshot(post_json("/v1/orders", order_payload()))
        .await
        .unwrap();
    assert_eq!(create_res.status(), StatusCode::CREATED);
    let create_body = body_json(create_res).await;
    let order_id = create_body["id"].as_str().unwrap();
    let version = create_body["version"].as_i64().unwrap();

    let response = app
        .clone()
        .oneshot(
            Request::post(&format!("/v1/orders/{order_id}/refund"))
                .header("content-type", "application/json")
                .header("x-customer-id", CUSTOMER_ID)
                .body(Body::from(
                    json!({ "order_id": order_id, "amount": 184.00, "reason": "customer request", "version": version })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["new_status"], "refunded");
}

#[tokio::test]
async fn cancel_nonexistent_order_returns_404() {
    let app = app();
    let missing = "00000000-0000-4000-8000-0000000000ff";
    let response = app
        .clone()
        .oneshot(
            Request::post(&format!("/v1/orders/{missing}/cancel"))
                .header("content-type", "application/json")
                .header("x-customer-id", CUSTOMER_ID)
                .body(Body::from(
                    json!({ "order_id": missing, "reason": "nope", "version": 1 }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = body_json(response).await;
    assert_eq!(body["code"], "order_not_found");
}

#[tokio::test]
async fn cancel_stale_version_returns_409() {
    let app = app();

    let create_res = app
        .clone()
        .oneshot(post_json("/v1/orders", order_payload()))
        .await
        .unwrap();
    assert_eq!(create_res.status(), StatusCode::CREATED);
    let create_body = body_json(create_res).await;
    let order_id = create_body["id"].as_str().unwrap();

    // Stale version (999 instead of 1)
    let response = app
        .clone()
        .oneshot(
            Request::post(&format!("/v1/orders/{order_id}/cancel"))
                .header("content-type", "application/json")
                .header("x-customer-id", CUSTOMER_ID)
                .body(Body::from(
                    json!({ "order_id": order_id, "reason": "stale", "version": 999 }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = body_json(response).await;
    assert_eq!(body["code"], "validation_error");
}

#[tokio::test]
async fn cancel_without_caller_header_returns_401() {
    let app = app();

    let create_res = app
        .clone()
        .oneshot(post_json("/v1/orders", order_payload()))
        .await
        .unwrap();
    assert_eq!(create_res.status(), StatusCode::CREATED);
    let create_body = body_json(create_res).await;
    let order_id = create_body["id"].as_str().unwrap();
    let version = create_body["version"].as_i64().unwrap();

    let response = app
        .clone()
        .oneshot(
            Request::post(&format!("/v1/orders/{order_id}/cancel"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "order_id": order_id, "reason": "customer request", "version": version })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let body = body_json(response).await;
    assert_eq!(body["code"], "unauthorized");
}

#[tokio::test]
async fn cancel_by_non_owner_returns_403() {
    let app = app();

    let create_res = app
        .clone()
        .oneshot(post_json("/v1/orders", order_payload()))
        .await
        .unwrap();
    assert_eq!(create_res.status(), StatusCode::CREATED);
    let create_body = body_json(create_res).await;
    let order_id = create_body["id"].as_str().unwrap();
    let version = create_body["version"].as_i64().unwrap();

    let response = app
        .clone()
        .oneshot(
            Request::post(&format!("/v1/orders/{order_id}/cancel"))
                .header("content-type", "application/json")
                .header("x-customer-id", OTHER_CUSTOMER_ID)
                .body(Body::from(
                    json!({ "order_id": order_id, "reason": "customer request", "version": version })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = body_json(response).await;
    assert_eq!(body["code"], "forbidden");
}

#[tokio::test]
async fn refund_by_non_owner_returns_403() {
    let app = app();

    let create_res = app
        .clone()
        .oneshot(post_json("/v1/orders", order_payload()))
        .await
        .unwrap();
    assert_eq!(create_res.status(), StatusCode::CREATED);
    let create_body = body_json(create_res).await;
    let order_id = create_body["id"].as_str().unwrap();
    let version = create_body["version"].as_i64().unwrap();

    let response = app
        .clone()
        .oneshot(
            Request::post(&format!("/v1/orders/{order_id}/refund"))
                .header("content-type", "application/json")
                .header("x-customer-id", OTHER_CUSTOMER_ID)
                .body(Body::from(
                    json!({ "order_id": order_id, "amount": 184.00, "reason": "customer request", "version": version })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = body_json(response).await;
    assert_eq!(body["code"], "forbidden");
}
