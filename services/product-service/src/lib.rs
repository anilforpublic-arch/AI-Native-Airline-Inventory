pub mod api;
pub mod handlers;
pub mod postgres;
pub mod store;

use crate::store::AppState;
use axum::routing::{delete, get, post, put};
use axum::Router;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(handlers::health))
        .route("/healthz", get(handlers::healthz))
        .route("/readyz", get(handlers::readyz))
        .route(
            "/v1/products",
            get(handlers::list_products).post(handlers::create_product),
        )
        .route(
            "/v1/products/{product_id}",
            get(handlers::get_product)
                .put(handlers::update_product)
                .delete(handlers::delete_product),
        )
        .route(
            "/v1/attributes",
            get(handlers::list_attributes).post(handlers::create_attribute),
        )
        .route(
            "/v1/attributes/{attribute_id}",
            get(handlers::get_attribute),
        )
        // N3e: attribute inheritance (FR-PRT-09) + compatibility (FR-PRT-10).
        // Static segments (`resolve`, `check`) win over `{id}` in axum 0.8's
        // router, so both coexist at the same level.
        .route(
            "/v1/attribute-overrides",
            get(handlers::list_attribute_overrides).post(handlers::create_attribute_override),
        )
        .route(
            "/v1/attribute-overrides/resolve",
            get(handlers::resolve_attribute_overrides),
        )
        .route(
            "/v1/attribute-overrides/{override_id}",
            put(handlers::update_attribute_override).delete(handlers::delete_attribute_override),
        )
        .route(
            "/v1/attribute-compatibility",
            get(handlers::list_attribute_compatibility)
                .post(handlers::create_attribute_compatibility),
        )
        .route(
            "/v1/attribute-compatibility/check",
            post(handlers::check_compatibility),
        )
        .route(
            "/v1/attribute-compatibility/{rule_id}",
            put(handlers::update_attribute_compatibility)
                .delete(handlers::delete_attribute_compatibility),
        )
        .with_state(state)
}
