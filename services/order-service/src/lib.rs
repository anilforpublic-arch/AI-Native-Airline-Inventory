//! Order Service - converts accepted offers into orders, mock payment,
//! servicing (cancel/refund), and ticket lifecycle.
//! PRD §3.4, §4.6.5

pub mod api;
pub mod handlers;
pub mod store;

use axum::routing::{get, post, put};
use axum::Router;

use crate::store::AppState;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(handlers::health))
        .route("/healthz", get(handlers::healthz))
        .route("/readyz", get(handlers::readyz))
        .route(
            "/v1/orders",
            get(handlers::list_orders).post(handlers::create_order),
        )
        .route(
            "/v1/orders/{order_id}",
            get(handlers::get_order).put(handlers::update_order),
        )
        .route("/v1/orders/{order_id}/cancel", post(handlers::cancel_order))
        .route("/v1/orders/{order_id}/refund", post(handlers::refund_order))
        .route(
            "/v1/payments/mock/authorize",
            post(handlers::mock_payment_authorize),
        )
        .with_state(state)
}
