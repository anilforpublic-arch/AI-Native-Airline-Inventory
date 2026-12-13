//! Order Service - converts accepted offers into orders, mock payment,
//! servicing (cancel/refund), and ticket lifecycle.
//! PRD §3.4, §4.6.5

pub mod api;
pub mod handlers;
pub mod store;

use axum::{
    extract::{rejection::JsonRejection, FromRequest, Json},
    http::{Request, StatusCode},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Router,
};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::handlers::auth::JwksClient;
use crate::store::AppState;

/// Custom JSON rejection handler that returns the standard ErrorBody shape
fn handle_json_rejection(err: JsonRejection) -> Response {
    let (status, code, message) = match err {
        JsonRejection::MissingJsonContentType(_) => (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "validation_error",
            "Content-Type must be application/json".to_string(),
        ),
        JsonRejection::JsonDataError(e) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            format!("Invalid JSON body: {}", e),
        ),
        JsonRejection::JsonSyntaxError(e) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation_error",
            format!("JSON syntax error: {}", e),
        ),
        JsonRejection::BytesRejection(e) => (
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
        Json(crate::api::ErrorBody {
            code: code.to_string(),
            message,
        }),
    )
        .into_response()
}

/// JSON extractor that converts rejection to standard ErrorBody
#[derive(Debug, Clone, Copy, Default)]
pub struct RejectionJson<T>(pub T);

#[async_trait::async_trait]
impl<S, T> FromRequest<S> for RejectionJson<T>
where
    S: Send + Sync,
    T: serde::de::DeserializeOwned + Send + 'static,
{
    type Rejection = Response;

    fn from_request(
        req: Request<axum::body::Body>,
        state: &S,
    ) -> Pin<Box<dyn Future<Output = Result<Self, Self::Rejection>> + Send + '_>> {
        Box::pin(async move {
            Json::<T>::from_request(req, state)
                .await
                .map(|json| RejectionJson(json.0))
                .map_err(handle_json_rejection)
        })
    }
}

pub fn router(state: AppState, jwks_client: Arc<dyn JwksClient>) -> Router {
    // Protected routes that require authentication
    let protected_routes = Router::new()
        .route("/v1/orders/{order_id}/cancel", post(handlers::cancel_order))
        .route("/v1/orders/{order_id}/refund", post(handlers::refund_order))
        .route("/v1/orders/{order_id}", put(handlers::update_order))
        .layer(middleware::from_fn_with_state(
            jwks_client.clone(),
            handlers::auth_middleware,
        ));

    // Unprotected routes - with JSON rejection handling
    Router::new()
        .route("/health", get(handlers::health))
        .route("/healthz", get(handlers::healthz))
        .route("/readyz", get(handlers::readyz))
        .route(
            "/v1/orders",
            get(handlers::list_orders).post(handlers::create_order),
        )
        .route("/v1/orders/{order_id}", get(handlers::get_order))
        .route(
            "/v1/payments/mock/authorize",
            post(handlers::mock_payment_authorize),
        )
        .merge(protected_routes)
        .with_state(state)
}
