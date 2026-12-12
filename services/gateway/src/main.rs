use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Json,
    routing::{get, post},
    Router,
};
use axum_extra::extract::CookieJar;
use governor::{Quota, RateLimiter};
use jsonwebtoken::{decode, decode_header, Algorithm, DecodingKey, Validation};
use jwks::Jwks;
use metrics_exporter_prometheus::PrometheusBuilder;
use tower::ServiceBuilder;
use tower_http::{
    cors::{Any, CorsLayer},
    limit::RequestBodyLimitLayer,
    trace::TraceLayer,
};
use tracing::{info, warn};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

mod auth;
mod health;
mod openapi;
mod rate_limit;
mod router;
mod sse;

use auth::{verify_token, AuthConfig, TokenClaims};
use health::HealthCheck;
use openapi::OpenApiSpec;
use rate_limit::RateLimitLayer;
use router::ServiceRouter;

#[derive(Clone)]
pub struct AppState {
    pub auth_config: Arc<AuthConfig>,
    pub service_router: Arc<ServiceRouter>,
    pub rate_limiter: Arc<
        RateLimiter<
            std::sync::Mutex<()>,
            governor::state::InMemoryState,
            governor::clock::DefaultClock,
        >,
    >,
    pub jwks: Arc<Jwks>,
    pub health_check: Arc<HealthCheck>,
    pub openapi_spec: Arc<OpenApiSpec>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Initialize tracing
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().json())
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    // Initialize Prometheus metrics
    let _prometheus = PrometheusBuilder::new()
        .install()
        .expect("Failed to install Prometheus recorder");

    // Load configuration
    let auth_config = Arc::new(AuthConfig::from_env()?);
    let service_router = Arc::new(ServiceRouter::from_env()?);
    let health_check = Arc::new(HealthCheck::new(service_router.clone()));
    let openapi_spec = Arc::new(OpenApiSpec::new());

    // Create JWKS client
    let jwks_uri = format!(
        "{}/.well-known/jwks.json",
        auth_config.jwks_endpoint.trim_end_matches('/')
    );
    let jwks = Arc::new(Jwks::new(jwks_uri.parse()?));

    // Create rate limiter (1000 requests per minute per key)
    let quota = Quota::per_minute(std::num::NonZeroU32::new(1000).unwrap());
    let rate_limiter = Arc::new(RateLimiter::direct(quota));

    let state = AppState {
        auth_config,
        service_router,
        rate_limiter,
        jwks,
        health_check,
        openapi_spec,
    };

    // Build router
    let app = create_router(state);

    // Start server
    let addr = SocketAddr::from(([0, 0, 0, 0], 8080));
    info!("Starting API Gateway on {}", addr);

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}

fn create_router(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any)
        .allow_credentials(true);

    let auth_layer = tower::ServiceBuilder::new()
        .layer(TraceLayer::new_for_http())
        .layer(RequestBodyLimitLayer::new(1024 * 1024)) // 1MB
        .layer(cors)
        .layer(RateLimitLayer::new(state.rate_limiter.clone()))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));

    Router::new()
        // Health check (no auth required)
        .route("/health", get(health_check_handler))
        .route("/metrics", get(metrics_handler))
        .route("/openapi.json", get(openapi_handler))
        // Auth endpoints
        .route("/v1/auth/token", post(token_handler))
        .route("/v1/auth/refresh", post(refresh_handler))
        .route("/v1/auth/revoke", post(revoke_handler))
        // Gateway routes (with auth)
        .nest(
            "/v1",
            auth_layer
                .route("/products", get(list_products).post(create_product))
                .route(
                    "/products/:id",
                    get(get_product).put(update_product).delete(delete_product),
                )
                .route("/flights", get(list_flights).post(create_flight))
                .route(
                    "/flights/:id",
                    get(get_flight).put(update_flight).delete(delete_flight),
                )
                .route("/flights/:id/equipment-swap", post(equipment_swap))
                .route("/inventory/availability", post(check_availability))
                .route(
                    "/inventory/guardrails",
                    get(get_guardrails).put(update_guardrails),
                )
                .route("/rules", get(list_rules).post(create_rule))
                .route(
                    "/rules/:id",
                    get(get_rule).put(update_rule).delete(delete_rule),
                )
                .route(
                    "/od/allocations",
                    get(list_od_allocations).post(create_od_allocation),
                )
                .route(
                    "/od/allocations/:id",
                    get(get_od_allocation).put(update_od_allocation),
                )
                .route("/holds", get(list_holds).post(create_hold))
                .route("/holds/:id", get(get_hold))
                .route("/offers", post(create_offer))
                .route("/offers/:id", get(get_offer).put(update_offer))
                .route("/orders", post(create_order))
                .route("/orders/:id", get(get_order).put(update_order))
                .route("/payments/mock/authorize", post(mock_payment_authorize))
                .route("/forecasts", get(get_forecasts))
                .route("/od-forecasts", get(get_od_forecasts))
                .route("/ai/recommendations", get(get_ai_recommendations))
                .route(
                    "/ai/recommendations/:id/approve",
                    post(approve_ai_recommendation),
                )
                .route(
                    "/ai/recommendations/:id/reject",
                    post(reject_ai_recommendation),
                )
                .route(
                    "/ai/recommendations/:id/rollback",
                    post(rollback_ai_recommendation),
                ),
        )
        // SSE endpoint for agent chat (Phase 2)
        .route("/v1/agent/chat", post(agent_chat_handler))
        .route("/v1/agent/sessions", get(list_agent_sessions))
        .route(
            "/v1/agent/sessions/:id",
            get(get_agent_session).delete(delete_agent_session),
        )
        // Admin endpoints
        .nest(
            "/v1/admin",
            auth_layer
                .route(
                    "/llm/providers",
                    get(list_llm_providers).post(create_llm_provider),
                )
                .route("/llm/models", get(list_llm_models).post(create_llm_model))
                .route(
                    "/llm/routing",
                    get(list_llm_routing).post(create_llm_routing),
                )
                .route(
                    "/llm/validation/runs",
                    get(list_validation_runs).post(create_validation_run),
                ),
        )
        .with_state(state)
}

// Middleware for authentication
async fn auth_middleware(
    State(state): State<AppState>,
    headers: HeaderMap,
    jar: CookieJar,
    mut request: axum::http::Request<axum::body::Body>,
    next: axum::middleware::Next,
) -> Result<axum::response::Response, StatusCode> {
    // Skip auth for health, metrics, openapi
    let path = request.uri().path();
    if path == "/health" || path == "/metrics" || path == "/openapi.json" {
        return Ok(next.run(request).await);
    }

    // Extract token from Authorization header or cookie
    let token = headers
        .get("Authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .or_else(|| jar.get("access_token").map(|c| c.value()))
        .ok_or(StatusCode::UNAUTHORIZED)?;

    // Verify token
    let claims = verify_token(&state.jwks, token, &state.auth_config)
        .await
        .map_err(|_| StatusCode::UNAUTHORIZED)?;

    // Add claims to request extensions
    request.extensions_mut().insert(claims);

    Ok(next.run(request).await)
}

// Health check handler
async fn health_check_handler(State(state): State<AppState>) -> Json<serde_json::Value> {
    let status = state.health_check.check().await;
    Json(serde_json::json!({
        "status": "ok",
        "service": "gateway",
        "checks": status
    }))
}

// Metrics handler
async fn metrics_handler() -> String {
    let encoder = metrics_exporter_prometheus::PrometheusBuilder::new().build_encoder();
    let mut buf = String::new();
    encoder.encode(&mut buf).unwrap();
    buf
}

// OpenAPI spec handler
async fn openapi_handler(State(state): State<AppState>) -> Json<utoipa::openapi::OpenApi> {
    Json(state.openapi_spec.get())
}

// Token handler (OAuth 2.0 token endpoint)
async fn token_handler(
    State(state): State<AppState>,
    Json(payload): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    // Implementation would handle:
    // - client_credentials grant
    // - authorization_code grant with PKCE
    // - refresh_token grant
    Ok(Json(serde_json::json!({
        "access_token": "mock_token",
        "token_type": "Bearer",
        "expires_in": 900,
        "refresh_token": "mock_refresh_token"
    })))
}

// Refresh token handler
async fn refresh_handler(
    State(state): State<AppState>,
    Json(payload): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    Ok(Json(serde_json::json!({
        "access_token": "new_mock_token",
        "token_type": "Bearer",
        "expires_in": 900,
        "refresh_token": "new_mock_refresh_token"
    })))
}

// Revoke token handler
async fn revoke_handler(
    State(state): State<AppState>,
    Json(payload): Json<serde_json::Value>,
) -> Result<StatusCode, StatusCode> {
    Ok(StatusCode::OK)
}

// Placeholder handlers for downstream service routes
async fn list_products() -> Json<serde_json::Value> {
    Json(serde_json::json!([]))
}
async fn create_product() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn get_product() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn update_product() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn delete_product() -> StatusCode {
    StatusCode::NO_CONTENT
}

async fn list_flights() -> Json<serde_json::Value> {
    Json(serde_json::json!([]))
}
async fn create_flight() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn get_flight() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn update_flight() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn delete_flight() -> StatusCode {
    StatusCode::NO_CONTENT
}
async fn equipment_swap() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}

async fn check_availability() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn get_guardrails() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn update_guardrails() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}

async fn list_rules() -> Json<serde_json::Value> {
    Json(serde_json::json!([]))
}
async fn create_rule() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn get_rule() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn update_rule() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn delete_rule() -> StatusCode {
    StatusCode::NO_CONTENT
}

async fn list_od_allocations() -> Json<serde_json::Value> {
    Json(serde_json::json!([]))
}
async fn create_od_allocation() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn get_od_allocation() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn update_od_allocation() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}

async fn list_holds() -> Json<serde_json::Value> {
    Json(serde_json::json!([]))
}
async fn create_hold() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn get_hold() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}

async fn create_offer() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn get_offer() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn update_offer() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}

async fn create_order() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn get_order() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn update_order() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}

async fn mock_payment_authorize() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn get_forecasts() -> Json<serde_json::Value> {
    Json(serde_json::json!([]))
}
async fn get_od_forecasts() -> Json<serde_json::Value> {
    Json(serde_json::json!([]))
}
async fn get_ai_recommendations() -> Json<serde_json::Value> {
    Json(serde_json::json!([]))
}
async fn approve_ai_recommendation() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn reject_ai_recommendation() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn rollback_ai_recommendation() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}

// Agent chat (SSE)
async fn agent_chat_handler() -> axum::response::Sse<
    impl futures::Stream<Item = Result<axum::response::sse::Event, std::convert::Infallible>>,
> {
    use axum::response::sse::{Event, KeepAlive};
    use futures::stream;
    use std::convert::Infallible;

    let stream = stream::once(async { Ok(Event::default().data("data: mock")) });
    axum::response::Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn list_agent_sessions() -> Json<serde_json::Value> {
    Json(serde_json::json!([]))
}
async fn get_agent_session() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn delete_agent_session() -> StatusCode {
    StatusCode::NO_CONTENT
}

// Admin LLM endpoints
async fn list_llm_providers() -> Json<serde_json::Value> {
    Json(serde_json::json!([]))
}
async fn create_llm_provider() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn list_llm_models() -> Json<serde_json::Value> {
    Json(serde_json::json!([]))
}
async fn create_llm_model() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn list_llm_routing() -> Json<serde_json::Value> {
    Json(serde_json::json!([]))
}
async fn create_llm_routing() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
async fn list_validation_runs() -> Json<serde_json::Value> {
    Json(serde_json::json!([]))
}
async fn create_validation_run() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}
