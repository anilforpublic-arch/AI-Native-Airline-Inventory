pub mod api;
pub mod handlers;
pub mod postgres;
pub mod store;

use axum::routing::{get, post, put, delete};
use axum::Router;
use crate::store::AppState;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(handlers::health))
        .route("/healthz", get(handlers::healthz))
        .route("/readyz", get(handlers::readyz))
        .route("/v1/rules", get(handlers::list_rules).post(handlers::create_rule))
        .route(
            "/v1/rules/{rule_id}",
            get(handlers::get_rule)
                .put(handlers::update_rule)
                .delete(handlers::delete_rule),
        )
        .route("/v1/rules/preview", post(handlers::preview_rule))
        .route("/v1/rules/validate", post(handlers::validate_rule))
        .with_state(state)
}
