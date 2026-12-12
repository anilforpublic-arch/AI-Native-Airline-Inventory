use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use uuid::Uuid;

use crate::api::{
    AttributeCreateRequest, AttributeOverrideCreateRequest, AttributeOverrideListQuery,
    AttributeOverrideResponse, AttributeOverrideUpdateRequest, AttributeResponse,
    CompatibilityCheckRequest, CompatibilityCreateRequest, CompatibilityListQuery,
    CompatibilityResponse, CompatibilityUpdateRequest, ErrorBody, OverrideResolveQuery,
    ProductCreateRequest, ProductListQuery, ProductPage, ProductResponse, ProductUpdateRequest,
};
use crate::store::{AppState, StoreError};

fn error_response(status: StatusCode, code: &str, message: impl std::fmt::Display) -> Response {
    (
        status,
        Json(ErrorBody {
            code: code.to_string(),
            message: message.to_string(),
        }),
    )
        .into_response()
}

fn map_store_error(err: StoreError) -> Response {
    match err {
        StoreError::ProductNotFound(_) => {
            error_response(StatusCode::NOT_FOUND, "product_not_found", err)
        }
        StoreError::ProductCodeExists(_) => {
            error_response(StatusCode::CONFLICT, "product_code_exists", err)
        }
        StoreError::AttributeNotFound(_) => {
            error_response(StatusCode::NOT_FOUND, "attribute_not_found", err)
        }
        StoreError::AttributeNameExists(_) => {
            error_response(StatusCode::CONFLICT, "attribute_name_exists", err)
        }
        StoreError::AttributeOverrideNotFound(_) => {
            error_response(StatusCode::NOT_FOUND, "attribute_override_not_found", err)
        }
        StoreError::AttributeOverrideExists(_) => {
            error_response(StatusCode::CONFLICT, "attribute_override_exists", err)
        }
        StoreError::CompatibilityRuleNotFound(_) => {
            error_response(StatusCode::NOT_FOUND, "compatibility_rule_not_found", err)
        }
        StoreError::CompatibilityRuleExists(_) => {
            error_response(StatusCode::CONFLICT, "compatibility_rule_exists", err)
        }
        StoreError::VersionConflict { .. } => {
            error_response(StatusCode::CONFLICT, "version_conflict", err)
        }
        StoreError::InvalidLifecycle(_) => {
            error_response(StatusCode::BAD_REQUEST, "invalid_lifecycle", err)
        }
        StoreError::Validation(_) => {
            error_response(StatusCode::BAD_REQUEST, "validation_error", err)
        }
        StoreError::Internal(_) => {
            error_response(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", err)
        }
    }
}

pub async fn create_product(
    State(state): State<AppState>,
    Json(req): Json<ProductCreateRequest>,
) -> Response {
    match state.store.create_product(req, None).await {
        Ok(record) => (
            StatusCode::CREATED,
            Json(ProductResponse::from_product(&record.product)),
        )
            .into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn get_product(State(state): State<AppState>, Path(product_id): Path<Uuid>) -> Response {
    match state.store.get_product(product_id).await {
        Ok(Some(record)) => Json(ProductResponse::from_product(&record.product)).into_response(),
        Ok(None) => error_response(
            StatusCode::NOT_FOUND,
            "product_not_found",
            format!("unknown product {product_id}"),
        ),
        Err(err) => map_store_error(err),
    }
}

pub async fn list_products(
    State(state): State<AppState>,
    Query(query): Query<ProductListQuery>,
) -> Response {
    match state.store.list_products(query).await {
        Ok((products, next_cursor)) => Json(ProductPage {
            items: products
                .into_iter()
                .map(|r| ProductResponse::from_product(&r.product))
                .collect(),
            next_cursor,
        })
        .into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn update_product(
    State(state): State<AppState>,
    Path(product_id): Path<Uuid>,
    Json(req): Json<ProductUpdateRequest>,
) -> Response {
    match state.store.update_product(product_id, req).await {
        Ok(record) => Json(ProductResponse::from_product(&record.product)).into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn delete_product(
    State(state): State<AppState>,
    Path(product_id): Path<Uuid>,
) -> Response {
    match state.store.delete_product(product_id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn create_attribute(
    State(state): State<AppState>,
    Json(req): Json<AttributeCreateRequest>,
) -> Response {
    match state.store.create_attribute(req).await {
        Ok(record) => (
            StatusCode::CREATED,
            Json(AttributeResponse::from_attribute(&record.attribute)),
        )
            .into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn get_attribute(
    State(state): State<AppState>,
    Path(attribute_id): Path<Uuid>,
) -> Response {
    match state.store.get_attribute(attribute_id).await {
        Ok(Some(record)) => {
            Json(AttributeResponse::from_attribute(&record.attribute)).into_response()
        }
        Ok(None) => error_response(
            StatusCode::NOT_FOUND,
            "attribute_not_found",
            format!("unknown attribute {attribute_id}"),
        ),
        Err(err) => map_store_error(err),
    }
}

pub async fn list_attributes(State(state): State<AppState>) -> Response {
    match state.store.list_attributes().await {
        Ok(attributes) => Json(
            attributes
                .into_iter()
                .map(|r| AttributeResponse::from_attribute(&r.attribute))
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(err) => map_store_error(err),
    }
}

// -- N3e: attribute inheritance (FR-PRT-09, DD-03) ---------------------------

pub async fn list_attribute_overrides(
    State(state): State<AppState>,
    Query(query): Query<AttributeOverrideListQuery>,
) -> Response {
    match state.store.list_attribute_overrides(query).await {
        Ok(records) => Json(
            records
                .iter()
                .map(AttributeOverrideResponse::from_record)
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn create_attribute_override(
    State(state): State<AppState>,
    Json(req): Json<AttributeOverrideCreateRequest>,
) -> Response {
    match state.store.create_attribute_override(req).await {
        Ok(record) => (
            StatusCode::CREATED,
            Json(AttributeOverrideResponse::from_record(&record)),
        )
            .into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn update_attribute_override(
    State(state): State<AppState>,
    Path(override_id): Path<Uuid>,
    Json(req): Json<AttributeOverrideUpdateRequest>,
) -> Response {
    match state
        .store
        .update_attribute_override(override_id, req)
        .await
    {
        Ok(record) => Json(AttributeOverrideResponse::from_record(&record)).into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn delete_attribute_override(
    State(state): State<AppState>,
    Path(override_id): Path<Uuid>,
) -> Response {
    match state.store.delete_attribute_override(override_id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => map_store_error(err),
    }
}

/// DD-03 resolution: flight ← route ← network merge.
pub async fn resolve_attribute_overrides(
    State(state): State<AppState>,
    Query(query): Query<OverrideResolveQuery>,
) -> Response {
    match state.store.resolve_attribute_overrides(query).await {
        Ok(result) => Json(result).into_response(),
        Err(err) => map_store_error(err),
    }
}

// -- N3e: attribute compatibility (FR-PRT-10, DD-03) -------------------------

pub async fn list_attribute_compatibility(
    State(state): State<AppState>,
    Query(query): Query<CompatibilityListQuery>,
) -> Response {
    match state.store.list_attribute_compatibility(query).await {
        Ok(records) => Json(
            records
                .iter()
                .map(CompatibilityResponse::from_record)
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn create_attribute_compatibility(
    State(state): State<AppState>,
    Json(req): Json<CompatibilityCreateRequest>,
) -> Response {
    match state.store.create_attribute_compatibility(req).await {
        Ok(record) => (
            StatusCode::CREATED,
            Json(CompatibilityResponse::from_record(&record)),
        )
            .into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn update_attribute_compatibility(
    State(state): State<AppState>,
    Path(rule_id): Path<Uuid>,
    Json(req): Json<CompatibilityUpdateRequest>,
) -> Response {
    match state
        .store
        .update_attribute_compatibility(rule_id, req)
        .await
    {
        Ok(record) => Json(CompatibilityResponse::from_record(&record)).into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn delete_attribute_compatibility(
    State(state): State<AppState>,
    Path(rule_id): Path<Uuid>,
) -> Response {
    match state.store.delete_attribute_compatibility(rule_id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => map_store_error(err),
    }
}

/// FR-PRT-10 enforcement point: may `candidate_product_id` attach to
/// `product_id`? (Offer assembly, N6.)
pub async fn check_compatibility(
    State(state): State<AppState>,
    Json(req): Json<CompatibilityCheckRequest>,
) -> Response {
    match state.store.check_compatibility(req).await {
        Ok(result) => Json(result).into_response(),
        Err(err) => map_store_error(err),
    }
}

/// Health check
pub async fn health() -> Response {
    Json(serde_json::json!({ "status": "ok" })).into_response()
}

/// Liveness probe (DD-09)
pub async fn healthz() -> Response {
    Json(serde_json::json!({ "status": "alive" })).into_response()
}

/// Readiness probe (DD-09)
pub async fn readyz() -> Response {
    Json(serde_json::json!({ "status": "ready" })).into_response()
}
