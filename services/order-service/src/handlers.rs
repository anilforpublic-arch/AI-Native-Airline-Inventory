//! Order Service handlers
//! PRD §3.4, §4.6.5
//!
//! Error codes are lowercase snake_case per DD-07.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use order_core::OrderError;
use serde_json::json;
use uuid::Uuid;

use crate::api::{
    ErrorBody, MockPaymentAuthorizeRequest, MockPaymentAuthorizeResponse, OrderCancelRequest,
    OrderCreateRequest, OrderListQuery, OrderPage, OrderRefundRequest, OrderResponse,
    OrderUpdateRequest, ServicingResponse,
};
use crate::store::AppState;

/// Map order errors to HTTP responses (DD-07 lowercase snake_case codes)
fn map_order_error(err: OrderError) -> Response {
    let (status, code) = match &err {
        OrderError::NotFound(_) => (StatusCode::NOT_FOUND, "order_not_found"),
        OrderError::DuplicateOrderId(_) => (StatusCode::CONFLICT, "duplicate_order_id"),
        OrderError::InvalidStatusTransition { .. } => {
            (StatusCode::CONFLICT, "invalid_status_transition")
        }
        OrderError::InvalidState(_) => (StatusCode::CONFLICT, "invalid_order_state"),
        OrderError::HoldNotFound(_) => (StatusCode::CONFLICT, "hold_not_found"),
        OrderError::HoldExpired(_) => (StatusCode::CONFLICT, "hold_expired"),
        OrderError::PaymentFailed(_) => (StatusCode::BAD_REQUEST, "payment_failed"),
        OrderError::PaymentNotFound(_) => (StatusCode::NOT_FOUND, "payment_not_found"),
        OrderError::InsufficientInventory => (StatusCode::CONFLICT, "insufficient_inventory"),
        OrderError::Validation(_) => (StatusCode::CONFLICT, "validation_error"),
        OrderError::Forbidden(_) => (StatusCode::FORBIDDEN, "forbidden"),
        OrderError::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
    };

    (
        status,
        Json(ErrorBody {
            code: code.to_string(),
            message: err.to_string(),
        }),
    )
        .into_response()
}

/// Extract the caller identity from the `X-Customer-Id` header.
///
/// Returns `Err` with a 401 response when the header is missing or
/// malformed, so servicing routes never proceed unauthenticated.
fn caller_id_from_headers(headers: &HeaderMap) -> Result<Uuid, Response> {
    let raw = headers
        .get("x-customer-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<Uuid>().ok());
    match raw {
        Some(id) => Ok(id),
        None => Err((
            StatusCode::UNAUTHORIZED,
            Json(ErrorBody {
                code: "unauthorized".to_string(),
                message: "missing or invalid X-Customer-Id header".to_string(),
            }),
        )
            .into_response()),
    }
}

/// Create order (converts accepted offer's hold into an order; PRD §3.4)
pub async fn create_order(
    State(state): State<AppState>,
    Json(req): Json<OrderCreateRequest>,
) -> Response {
    match state.store.create_order(req, None).await {
        Ok((record, passengers)) => (
            StatusCode::CREATED,
            Json(OrderResponse::from_order(&record, passengers)),
        )
            .into_response(),
        Err(err) => map_order_error(err),
    }
}

/// Get order by internal UUID
pub async fn get_order(State(state): State<AppState>, Path(order_id): Path<Uuid>) -> Response {
    match state.store.get_order(order_id).await {
        Ok(Some((record, passengers))) => {
            Json(OrderResponse::from_order(&record, passengers)).into_response()
        }
        Ok(None) => map_order_error(OrderError::NotFound(order_id)),
        Err(err) => map_order_error(err),
    }
}

/// List orders (paginated, filtered)
pub async fn list_orders(
    State(state): State<AppState>,
    Query(query): Query<OrderListQuery>,
) -> Response {
    match state.store.list_orders(query).await {
        Ok((records, next_cursor)) => Json(OrderPage {
            items: records
                .iter()
                .map(|(record, passengers)| OrderResponse::from_order(record, passengers.clone()))
                .collect(),
            next_cursor,
        })
        .into_response(),
        Err(err) => map_order_error(err),
    }
}

/// Update order (status / payment status / ticket number, optimistic concurrency)
pub async fn update_order(
    State(state): State<AppState>,
    Path(order_id): Path<Uuid>,
    Json(req): Json<OrderUpdateRequest>,
) -> Response {
    match state.store.update_order(order_id, req).await {
        Ok(record) => {
            // Response shape includes passengers; refetch for completeness
            match state.store.get_order(order_id).await {
                Ok(Some((_, passengers))) => {
                    Json(OrderResponse::from_order(&record, passengers)).into_response()
                }
                _ => Json(OrderResponse::from_order(&record, Vec::new())).into_response(),
            }
        }
        Err(err) => map_order_error(err),
    }
}

/// Mock payment authorization (PRD §3.4.1, §14.4 D8; contract /v1/payments/mock/authorize)
pub async fn mock_payment_authorize(
    State(state): State<AppState>,
    Json(req): Json<MockPaymentAuthorizeRequest>,
) -> Response {
    match state.store.authorize_payment(req).await {
        Ok((record, payment)) => {
            let response = MockPaymentAuthorizeResponse {
                order_id: record.order.id,
                authorization_id: payment.authorization_id,
                payment_id: payment.payment_id.unwrap_or_default(),
                status: format!("{:?}", payment.status).to_lowercase(),
                authorized_at: payment.authorized_at,
                expires_at: payment.expires_at.unwrap_or(payment.authorized_at),
            };
            Json(response).into_response()
        }
        Err(err) => map_order_error(err),
    }
}

/// Cancel servicing route — POST /v1/orders/{order_id}/cancel
pub async fn cancel_order(
    State(state): State<AppState>,
    Path(order_id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<OrderCancelRequest>,
) -> Response {
    let caller_id = match caller_id_from_headers(&headers) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    match state
        .store
        .cancel_order(
            crate::api::OrderCancelRequest {
                order_id,
                reason: req.reason,
                version: req.version,
            },
            caller_id,
        )
        .await
    {
        Ok(record) => (
            StatusCode::OK,
            Json(ServicingResponse {
                order_id: record.order.id,
                new_status: record.order.status,
                new_payment_status: record.order.payment_status,
                message: format!("order {} cancelled", order_id),
            }),
        )
            .into_response(),
        Err(err) => map_order_error(err),
    }
}

/// Refund servicing route — POST /v1/orders/{order_id}/refund
pub async fn refund_order(
    State(state): State<AppState>,
    Path(order_id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<OrderRefundRequest>,
) -> Response {
    let caller_id = match caller_id_from_headers(&headers) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    match state
        .store
        .refund_order(
            crate::api::OrderRefundRequest {
                order_id,
                amount: req.amount,
                reason: req.reason,
                version: req.version,
            },
            caller_id,
        )
        .await
    {
        Ok(record) => (
            StatusCode::OK,
            Json(ServicingResponse {
                order_id: record.order.id,
                new_status: record.order.status,
                new_payment_status: record.order.payment_status,
                message: format!("order {} refunded", order_id),
            }),
        )
            .into_response(),
        Err(err) => map_order_error(err),
    }
}

/// Health check (legacy route kept for continuity)
pub async fn health() -> Response {
    Json(json!({"status": "ok"})).into_response()
}

/// Liveness probe (DD-09)
pub async fn healthz() -> Response {
    Json(json!({"status": "alive"})).into_response()
}

/// Readiness probe (DD-09)
pub async fn readyz() -> Response {
    Json(json!({"status": "ready"})).into_response()
}
