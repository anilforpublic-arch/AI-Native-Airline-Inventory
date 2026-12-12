use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use uuid::Uuid;

use crate::api::{
    ErrorBody, RuleCreateRequest, RuleListQuery, RulePage, RulePreviewRequest, RulePreviewResponse,
    RuleResponse, RuleUpdateRequest, RuleValidateRequest, RuleValidateResponse,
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
        StoreError::RuleNotFound(_) => error_response(StatusCode::NOT_FOUND, "rule_not_found", err),
        StoreError::VersionConflict { .. } => {
            error_response(StatusCode::CONFLICT, "version_conflict", err)
        }
        StoreError::SchemaValidation(_) => error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "schema_validation_failed",
            err,
        ),
        StoreError::PreviewError(_) => {
            error_response(StatusCode::BAD_REQUEST, "preview_error", err)
        }
        StoreError::Internal(_) => {
            error_response(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", err)
        }
    }
}

pub async fn create_rule(
    State(state): State<AppState>,
    Json(req): Json<RuleCreateRequest>,
) -> Response {
    match state.store.create_rule(req, None).await {
        Ok(record) => (StatusCode::CREATED, Json(RuleResponse::from_rule(&record))).into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn get_rule(State(state): State<AppState>, Path(rule_id): Path<Uuid>) -> Response {
    match state.store.get_rule(rule_id).await {
        Ok(Some(record)) => Json(RuleResponse::from_rule(&record)).into_response(),
        Ok(None) => error_response(
            StatusCode::NOT_FOUND,
            "rule_not_found",
            format!("unknown rule {rule_id}"),
        ),
        Err(err) => map_store_error(err),
    }
}

pub async fn list_rules(
    State(state): State<AppState>,
    Query(query): Query<RuleListQuery>,
) -> Response {
    match state.store.list_rules(query).await {
        Ok((rules, next_cursor)) => Json(RulePage {
            items: rules.iter().map(RuleResponse::from_rule).collect(),
            next_cursor,
        })
        .into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn update_rule(
    State(state): State<AppState>,
    Path(rule_id): Path<Uuid>,
    Json(req): Json<RuleUpdateRequest>,
) -> Response {
    match state.store.update_rule(rule_id, req).await {
        Ok(record) => Json(RuleResponse::from_rule(&record)).into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn delete_rule(State(state): State<AppState>, Path(rule_id): Path<Uuid>) -> Response {
    match state.store.delete_rule(rule_id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn preview_rule(
    State(state): State<AppState>,
    Json(req): Json<RulePreviewRequest>,
) -> Response {
    match state.store.preview_rule(req).await {
        Ok(response) => Json(response).into_response(),
        Err(err) => map_store_error(err),
    }
}

pub async fn validate_rule(
    State(state): State<AppState>,
    Json(req): Json<RuleValidateRequest>,
) -> Response {
    match state.store.validate_rule(req).await {
        Ok(response) => Json(response).into_response(),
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
