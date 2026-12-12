//! Offer Service - Main entry point
//! PRD §3.3, §4.2
//!
//! Conventions (DD-06, DD-09):
//! - Default bind address 0.0.0.0:8083 (offer service port per decision log DD-06)
//! - DATABASE_URL unset -> in-memory backend (same convention as inventory-service)
//! - Structured tracing via tracing-subscriber with RUST_LOG env filter

use offer_service::{router, store::AppState};
use std::net::SocketAddr;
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

    let state = match std::env::var("DATABASE_URL") {
        Ok(url) => {
            tracing::info!("offer-service: using postgres backend");
            AppState::postgres(&url).await?
        }
        Err(_) => {
            tracing::info!("offer-service: DATABASE_URL not set, using in-memory backend");
            AppState::memory()
        }
    };

    let bind_addr: SocketAddr = std::env::var("BIND_ADDR")
        .unwrap_or_else(|_| "0.0.0.0:8083".into())
        .parse()?;

    let app = router(state);

    tracing::info!("offer-service starting on {}", bind_addr);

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
