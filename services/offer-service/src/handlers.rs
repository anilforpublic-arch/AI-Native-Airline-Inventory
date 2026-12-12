//! Offer Service handlers
//! PRD §3.3, §4.6.4

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use offer_core::OfferError;
use serde_json::json;
use uuid::Uuid;

use crate::api::{
    ErrorBody, OfferAcceptRequest, OfferAcceptResponse, OfferCreateRequest, OfferListQuery,
    OfferPage, OfferPriceRequest, OfferPriceResponse, OfferResponse, OfferUpdateRequest,
};
use crate::store::AppState;

/// Map store errors to HTTP responses
fn map_offer_error(err: OfferError) -> Response {
    // Error codes are lowercase snake_case per DD-07 (contracts/openapi.yaml convention)
    let (status, code) = match &err {
        OfferError::NotFound(_) => (StatusCode::NOT_FOUND, "offer_not_found"),
        OfferError::DuplicateOfferId(_) => (StatusCode::CONFLICT, "duplicate_offer_id"),
        OfferError::InvalidStatusTransition { .. } => {
            (StatusCode::BAD_REQUEST, "invalid_status_transition")
        }
        OfferError::Expired(_) => (StatusCode::BAD_REQUEST, "offer_expired"),
        OfferError::InvalidState(_) => (StatusCode::BAD_REQUEST, "invalid_offer_state"),
        OfferError::ComponentNotFound(_) => (StatusCode::BAD_REQUEST, "component_not_found"),
        OfferError::ProductNotFound(_) => (StatusCode::NOT_FOUND, "product_not_found"),
        OfferError::InsufficientInventory(_) => (StatusCode::CONFLICT, "insufficient_inventory"),
        OfferError::Validation(_) => (StatusCode::BAD_REQUEST, "validation_error"),
        OfferError::Internal(_) => (StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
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

/// Create offer
pub async fn create_offer(
    State(state): State<AppState>,
    Json(req): Json<OfferCreateRequest>,
) -> Response {
    match state.store.create_offer(req, None).await {
        Ok(record) => (
            StatusCode::CREATED,
            Json(OfferResponse::from_offer(&record)),
        )
            .into_response(),
        Err(err) => map_offer_error(err),
    }
}

/// Get offer by ID
pub async fn get_offer(State(state): State<AppState>, Path(offer_id): Path<Uuid>) -> Response {
    match state.store.get_offer(offer_id).await {
        Ok(Some(record)) => Json(OfferResponse::from_offer(&record)).into_response(),
        Ok(None) => map_offer_error(OfferError::NotFound(offer_id)),
        Err(err) => map_offer_error(err),
    }
}

/// List offers
pub async fn list_offers(
    State(state): State<AppState>,
    Query(query): Query<OfferListQuery>,
) -> Response {
    match state.store.list_offers(query).await {
        Ok((offers, next_cursor)) => Json(OfferPage {
            items: offers.iter().map(OfferResponse::from_offer).collect(),
            next_cursor,
        })
        .into_response(),
        Err(err) => map_offer_error(err),
    }
}

/// Update offer
pub async fn update_offer(
    State(state): State<AppState>,
    Path(offer_id): Path<Uuid>,
    Json(req): Json<OfferUpdateRequest>,
) -> Response {
    match state.store.update_offer(offer_id, req).await {
        Ok(record) => Json(OfferResponse::from_offer(&record)).into_response(),
        Err(err) => map_offer_error(err),
    }
}

/// Delete offer
pub async fn delete_offer(State(state): State<AppState>, Path(offer_id): Path<Uuid>) -> Response {
    match state.store.delete_offer(offer_id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => map_offer_error(err),
    }
}

/// Price offer
pub async fn price_offer(
    State(state): State<AppState>,
    Path(offer_id): Path<Uuid>,
    Json(req): Json<OfferPriceRequest>,
) -> Response {
    match state.store.price_offer(offer_id, req).await {
        Ok(response) => Json(response).into_response(),
        Err(err) => map_offer_error(err),
    }
}

/// Accept offer (creates seat hold)
pub async fn accept_offer(
    State(state): State<AppState>,
    Path(offer_id): Path<Uuid>,
    Json(req): Json<OfferAcceptRequest>,
) -> Response {
    match state.store.accept_offer(offer_id, req).await {
        Ok(response) => (StatusCode::CREATED, Json(response)).into_response(),
        Err(err) => map_offer_error(err),
    }
}

/// Health check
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
