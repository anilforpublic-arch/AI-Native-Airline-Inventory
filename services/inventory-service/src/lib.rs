pub mod api;
pub mod flights;
pub mod forecasts;
pub mod handlers;
pub mod postgres;
pub mod redis;
pub mod seed;
pub mod store;

use axum::routing::{get, post};
use axum::Router;
use tower_http::cors::{Any, CorsLayer};

use crate::store::AppState;

pub fn router(state: AppState) -> Router {
    // CORS layer for browser SPA access
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([
            axum::http::Method::GET,
            axum::http::Method::POST,
            axum::http::Method::PUT,
            axum::http::Method::DELETE,
        ])
        .allow_headers([
            axum::http::header::AUTHORIZATION,
            axum::http::header::CONTENT_TYPE,
        ])
        .allow_credentials(false);

    Router::new()
        .route("/health", get(handlers::health))
        .route("/healthz", get(handlers::healthz))
        .route("/readyz", get(handlers::readyz))
        .route("/v1/inventory/availability", post(handlers::availability))
        .route(
            "/v1/holds",
            get(handlers::list_holds).post(handlers::create_hold),
        )
        .route("/v1/holds/{hold_id}", get(handlers::get_hold))
        // N3c: two-step hold lifecycle (FR-HLD-07 / AC-07 / EC-03 / EC-14).
        // Order creation (N7) confirms a hold via POST /v1/holds/{id}/confirm;
        // these endpoints also give the E2E suite a clean way to exercise the
        // confirm/release transitions and their 409 failure modes.
        .route("/v1/holds/{hold_id}/confirm", post(handlers::confirm_hold))
        .route("/v1/holds/{hold_id}/release", post(handlers::release_hold))
        .route(
            "/v1/inventory/guardrails",
            get(handlers::get_guardrails).put(handlers::put_guardrails),
        )
        // N2: flight management (PRD §4.6.9, FR-FLT-01..05)
        .route(
            "/v1/flights",
            get(handlers::list_flights).post(handlers::create_flight),
        )
        .route(
            "/v1/flights/{flight_id}",
            get(handlers::get_flight).put(handlers::update_flight),
        )
        .route(
            "/v1/flights/{flight_id}/equipment-swap",
            post(handlers::equipment_swap),
        )
        // N3d: ancillary count-based caps (DD-02; FR-PRT-03/FR-INV-12).
        .route(
            "/v1/flights/{flight_id}/ancillary-caps",
            get(handlers::list_ancillary_caps),
        )
        .route(
            "/v1/inventory/ancillary-caps/consume",
            post(handlers::consume_ancillary),
        )
        .route(
            "/v1/inventory/ancillary-caps/restore",
            post(handlers::restore_ancillary),
        )
        // Baseline demand forecasts (read-only, D15): GET only — writes are
        // generation-only (seed / flight mutations), never via these routes.
        .route("/v1/forecasts", get(handlers::list_forecasts))
        .route("/v1/od-forecasts", get(handlers::list_od_forecasts))
        .layer(cors)
        .with_state(state)
}
