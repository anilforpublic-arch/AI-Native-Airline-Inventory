pub mod handlers;
pub mod store;

use axum::routing::get;
use axum::Router;
use observability::correlation_id_middleware;

use crate::store::AppState;

pub fn router(state: AppState) -> Router {
    Router::new()
        .layer(correlation_id_middleware())
        .route("/health", get(handlers::health))
        .route("/healthz", get(handlers::healthz))
        .route("/readyz", get(handlers::readyz))
        .route(
            "/v1/templates",
            get(handlers::list_templates).post(handlers::create_template),
        )
        .route("/v1/templates/{id}", get(handlers::get_template))
        .route(
            "/v1/notifications",
            get(handlers::list_notifications).post(handlers::send_notification),
        )
        .route("/v1/notifications/{id}", get(handlers::get_notification))
        .with_state(state)
}
