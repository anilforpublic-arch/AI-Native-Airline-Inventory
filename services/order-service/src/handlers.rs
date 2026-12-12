//! Order Service handlers
//! PRD §3.4, §4.6.5
//!
//! Error codes are lowercase snake_case per DD-07.

use crate::RejectionJson;
use axum::{
    extract::{Path, Query, Request, State},
    http::{header::AUTHORIZATION, HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use jsonwebtoken::{decode, decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};
use order_core::OrderError;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

use crate::api::{
    ErrorBody, MockPaymentAuthorizeRequest, MockPaymentAuthorizeResponse, OrderCancelRequest,
    OrderCreateRequest, OrderListQuery, OrderPage, OrderRefundRequest, OrderResponse,
    OrderUpdateRequest, ServicingResponse,
};
use crate::store::AppState;

/// Convert a (StatusCode, ErrorBody) tuple into a Response
fn error_response(status: StatusCode, code: &str, message: String) -> Response {
    (
        status,
        Json(ErrorBody {
            code: code.to_string(),
            message,
        }),
    )
        .into_response()
}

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

/// JSON rejection handler - converts Axum's JSON deserialization errors
/// into the standard ErrorBody shape with "validation_error" code.
pub fn json_rejection_handler(err: axum::extract::rejection::JsonRejection) -> Response {
    let (status, code, message) = match err {
        axum::extract::rejection::JsonRejection::MissingJsonContentType(_) => (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "validation_error",
            "Content-Type must be application/json".to_string(),
        ),
        axum::extract::rejection::JsonRejection::JsonDataError(e) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            format!("Invalid JSON body: {}", e),
        ),
        axum::extract::rejection::JsonRejection::JsonSyntaxError(e) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            format!("JSON syntax error: {}", e),
        ),
        axum::extract::rejection::JsonRejection::BytesRejection(e) => (
            StatusCode::BAD_REQUEST,
            "validation_error",
            format!("Failed to read request body: {}", e),
        ),
        _ => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            err.to_string(),
        ),
    };

    (
        status,
        Json(ErrorBody {
            code: code.to_string(),
            message,
        }),
    )
        .into_response()
}

// Authentication module for order-service
pub mod auth {
    use super::*;
    use axum::extract::FromRequestParts;
    use std::sync::Arc;

    /// JWT claims structure - matches gateway TokenClaims
    /// Uses `sub` as customer identity, not a separate `customer_id` claim
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct Claims {
        pub sub: String,        // subject (customer_id as UUID string)
        pub iss: String,        // issuer
        pub aud: String,        // audience
        pub exp: usize,         // expiration
        pub iat: usize,         // issued at
        pub roles: Vec<String>, // roles from gateway token
    }

    /// JWKS client trait for verifying tokens
    #[async_trait::async_trait]
    pub trait JwksClient: Send + Sync + 'static {
        async fn verify_token(&self, token: &str) -> Result<Claims, StatusCode>;
    }

    /// Production JWKS client using RS256 and JWKS endpoint
    /// Mirrors gateway's JWKS handling with proper issuer/audience validation
    #[derive(Clone)]
    pub struct ProductionJwksClient {
        jwks: Arc<JwkSet>,
        issuer: String,
        audience: String,
    }

    impl ProductionJwksClient {
        pub async fn new(jwks_url: &str) -> Result<Self, reqwest::Error> {
            let response = reqwest::get(jwks_url).await?;
            let jwks: JwkSet = response.json().await?;
            // Use same env vars as gateway (services/gateway/src/auth.rs:22-24)
            let issuer =
                std::env::var("AUTH_ISSUER").unwrap_or_else(|_| "https://auth.airline.com".into());
            let audience = std::env::var("AUTH_AUDIENCE").unwrap_or_else(|_| "airline-api".into());
            Ok(Self {
                jwks: Arc::new(jwks),
                issuer,
                audience,
            })
        }

        fn get_decoding_key(&self, kid: &str) -> Option<DecodingKey> {
            self.jwks
                .keys
                .iter()
                .find(|k| k.common.key_id.as_deref() == Some(kid))
                .and_then(|k| DecodingKey::from_jwk(k).ok())
        }
    }

    #[async_trait::async_trait]
    impl JwksClient for ProductionJwksClient {
        async fn verify_token(&self, token: &str) -> Result<Claims, StatusCode> {
            let header = decode_header(token).map_err(|_| StatusCode::UNAUTHORIZED)?;
            let kid = header.kid.ok_or(StatusCode::UNAUTHORIZED)?;

            let decoding_key = self
                .get_decoding_key(&kid)
                .ok_or(StatusCode::UNAUTHORIZED)?;

            let mut validation = Validation::new(Algorithm::RS256);
            validation.validate_exp = true;
            validation.validate_aud = true;
            validation.set_issuer(&[&self.issuer]);
            validation.set_audience(&[&self.audience]);
            // Allow some clock skew
            validation.leeway = 60;

            let token_data = decode::<Claims>(token, &decoding_key, &validation)
                .map_err(|_| StatusCode::UNAUTHORIZED)?;

            Ok(token_data.claims)
        }
    }

    /// Extract and verify the bearer token from the Authorization header
    pub fn extract_bearer_token(headers: &HeaderMap) -> Result<String, StatusCode> {
        let auth_header = headers
            .get(AUTHORIZATION)
            .and_then(|h| h.to_str().ok())
            .ok_or(StatusCode::UNAUTHORIZED)?;

        auth_header
            .strip_prefix("Bearer ")
            .ok_or(StatusCode::UNAUTHORIZED)
            .map(|s| s.to_string())
    }

    /// Extension to hold authenticated claims
    #[derive(Clone)]
    pub struct Authenticated(pub Claims);

    impl<S> FromRequestParts<S> for Authenticated
    where
        S: Send + Sync,
    {
        type Rejection = Response;

        async fn from_request_parts(
            parts: &mut axum::http::request::Parts,
            _state: &S,
        ) -> Result<Self, Self::Rejection> {
            // Read the Authenticated claims inserted by auth_middleware
            let claims = parts.extensions.get::<Authenticated>().ok_or_else(|| {
                error_response(
                    StatusCode::UNAUTHORIZED,
                    "unauthorized",
                    "missing authentication".to_string(),
                )
            })?;

            Ok(claims.clone())
        }
    }
}

pub use auth::{Authenticated, JwksClient, ProductionJwksClient};

/// Authentication middleware for order-service
/// Extracts and verifies JWT token, adds Authenticated claims to request extensions
pub async fn auth_middleware(
    State(jwks_client): State<Arc<dyn JwksClient>>,
    mut request: Request,
    next: Next,
) -> Result<Response, Response> {
    let headers = request.headers().clone();
    let token = auth::extract_bearer_token(&headers).map_err(|_| {
        error_response(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "missing or invalid Authorization header".to_string(),
        )
    })?;

    let claims = jwks_client.verify_token(&token).await.map_err(|_| {
        error_response(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "invalid or expired token".to_string(),
        )
    })?;

    // Insert Authenticated claims for the extractor to read
    request.extensions_mut().insert(auth::Authenticated(claims));

    Ok(next.run(request).await)
}

/// Create order (converts accepted offer's hold into an order; PRD §3.4)
pub async fn create_order(
    State(state): State<AppState>,
    RejectionJson(req): RejectionJson<OrderCreateRequest>,
) -> Response {
    // Validate required customer_id field
    let customer_id = match req.customer_id {
        Some(id) => id,
        None => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "validation_error",
                "missing required field: customer_id".to_string(),
            );
        }
    };

    // Create a new request with the required customer_id
    let req_with_customer = crate::api::OrderCreateRequest {
        customer_id: Some(customer_id),
        ..req
    };

    match state.store.create_order(req_with_customer, None).await {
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
    Authenticated(auth): Authenticated,
    Path(order_id): Path<Uuid>,
    RejectionJson(req): RejectionJson<OrderUpdateRequest>,
) -> Response {
    let caller_id = match auth.sub.parse::<Uuid>() {
        Ok(id) => id,
        Err(_) => {
            return error_response(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "invalid subject claim in token".to_string(),
            );
        }
    };

    // First check ownership by fetching the order
    match state.store.get_order(order_id).await {
        Ok(Some((record, _))) => {
            if record.order.customer_id != Some(caller_id) {
                return error_response(
                    StatusCode::FORBIDDEN,
                    "forbidden",
                    "caller does not own this order".to_string(),
                );
            }
        }
        Ok(None) => {
            return map_order_error(OrderError::NotFound(order_id));
        }
        Err(err) => return map_order_error(err),
    }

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
    RejectionJson(req): RejectionJson<MockPaymentAuthorizeRequest>,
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
    Authenticated(auth): Authenticated,
    Path(order_id): Path<Uuid>,
    RejectionJson(req): RejectionJson<OrderCancelRequest>,
) -> Response {
    let caller_id = match auth.sub.parse::<Uuid>() {
        Ok(id) => id,
        Err(_) => {
            return error_response(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "invalid subject claim in token".to_string(),
            );
        }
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
    Authenticated(auth): Authenticated,
    Path(order_id): Path<Uuid>,
    RejectionJson(req): RejectionJson<OrderRefundRequest>,
) -> Response {
    let caller_id = match auth.sub.parse::<Uuid>() {
        Ok(id) => id,
        Err(_) => {
            return error_response(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "invalid subject claim in token".to_string(),
            );
        }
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
