//! Inventory Service - Main entry point
//! PRD §3.2, §5.2.2
//!
//! Conventions (DD-06, DD-09):
//! - Default bind address 0.0.0.0:8080 (inventory service port per decision log DD-06)
//! - DATABASE_URL unset -> in-memory backend

use inventory_service::{router, store::AppState};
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
            tracing::info!("inventory-service: using postgres backend");
            AppState::postgres(&url).await?
        }
        Err(_) => {
            tracing::info!("inventory-service: DATABASE_URL not set, using in-memory backend");
            AppState::memory()
        }
    };

    let bind_addr: SocketAddr = std::env::var("BIND_ADDR")
        .unwrap_or_else(|_| "0.0.0.0:8080".into())
        .parse()?;

    // N3c hold-expiry sweeper (Postgres backend only). Reconciles the Redis TTL
    // cache against Postgres (the durable source of truth) and releases overdue
    // holds, emitting `inventory.hold.expired`. Best-effort: a failed sweep is
    // logged and retried on the next tick. Interval via HOLD_SWEEP_SECS (default
    // 30s). The first tick fires immediately so a restart reconciles stale
    // Redis keys left by a previous run.
    if let Some(postgres) = state.postgres.clone() {
        let sweep_secs: u64 = std::env::var("HOLD_SWEEP_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|secs| *secs > 0)
            .unwrap_or(30);
        tokio::spawn(async move {
            let mut ticker =
                tokio::time::interval(std::time::Duration::from_secs(sweep_secs));
            // Never pile up sweeps if one overruns the interval.
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                match postgres.sweep_holds().await {
                    Ok(report) => {
                        if report.expired > 0
                            || report.re_mirrored > 0
                            || report.orphans_cleaned > 0
                        {
                            tracing::info!(
                                expired = report.expired,
                                re_mirrored = report.re_mirrored,
                                orphans_cleaned = report.orphans_cleaned,
                                "hold sweep reconciled Redis cache"
                            );
                        }
                    }
                    Err(e) => tracing::warn!(error = %e, "hold sweep failed; will retry"),
                }
            }
        });
    }

    let app = router(state);

    tracing::info!("inventory-service starting on {}", bind_addr);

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