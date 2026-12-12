//! Order Service - Main entry point
//! PRD §3.4, §4.2
//!
//! Conventions (DD-06, DD-09):
//! - Default bind address 0.0.0.0:8084 (order service port per decision log DD-06)
//! - DATABASE_URL unset -> in-memory backend (same convention as inventory-service)
//! - JWKS_URL env var for JWT verification (required for authenticated routes)

use order_service::{handlers::auth::ProductionJwksClient, router, store::AppState};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::signal;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::new(
            std::env::var("RUST_LOG").unwrap_or_else(|_| "info,sqlx=warn".into()),
        ))
        .with(tracing_subscriber::fmt::layer())
        .init();

    // Initialize JWKS client for JWT verification
    let jwks_url = std::env::var("JWKS_URL")
        .unwrap_or_else(|_| "http://localhost:8080/.well-known/jwks.json".into());
    let jwks_client = Arc::new(ProductionJwksClient::new(&jwks_url).await?);
    tracing::info!("order-service: JWKS client initialized with {}", jwks_url);

    let state = match std::env::var("DATABASE_URL") {
        Ok(url) => {
            tracing::info!("order-service: using postgres backend");
            AppState::postgres(&url).await?
        }
        Err(_) => {
            tracing::info!("order-service: DATABASE_URL not set, using in-memory backend");
            AppState::memory()
        }
    };

    let bind_addr: SocketAddr = std::env::var("BIND_ADDR")
        .unwrap_or_else(|_| "0.0.0.0:8084".into())
        .parse()?;

    let app = router(state, jwks_client);

    tracing::info!("order-service starting on {}", bind_addr);

    let listener = tokio::net::TcpListener::bind(bind_addr).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        signal::ctrl_c()
            .await
            .expect("Failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("Failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tracing::info!("Signal received, starting graceful shutdown");
}
