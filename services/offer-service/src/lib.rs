pub mod api;
pub mod handlers;
pub mod postgres;
pub mod store;

use axum::routing::{delete, get, post, put};
use axum::Router;

use crate::store::AppState;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(handlers::health))
        .route("/healthz", get(handlers::healthz))
        .route("/readyz", get(handlers::readyz))
        .route(
            "/v1/offers",
            get(handlers::list_offers).post(handlers::create_offer),
        )
        .route(
            "/v1/offers/{offer_id}",
            get(handlers::get_offer)
                .put(handlers::update_offer)
                .delete(handlers::delete_offer),
        )
        .route("/v1/offers/{offer_id}/price", post(handlers::price_offer))
        .route("/v1/offers/{offer_id}/accept", post(handlers::accept_offer))
        .with_state(state)
}
