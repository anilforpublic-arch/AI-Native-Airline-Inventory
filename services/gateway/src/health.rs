use std::collections::HashMap;
use std::sync::Arc;

use crate::router::ServiceRouter;
use anyhow::Result;

#[derive(Clone)]
pub struct HealthCheck {
    service_router: Arc<ServiceRouter>,
}

impl HealthCheck {
    pub fn new(service_router: Arc<ServiceRouter>) -> Self {
        Self { service_router }
    }

    pub async fn check(&self) -> HashMap<String, serde_json::Value> {
        let mut checks = HashMap::new();

        // Check downstream services
        let service_health = self.service_router.check_all_health().await;
        for (name, healthy) in service_health {
            checks.insert(
                format!("service_{}", name),
                serde_json::json!({
                    "healthy": healthy,
                    "type": "dependency"
                }),
            );
        }

        // Check database connectivity (if configured)
        // This would require a database connection pool in state

        // Check Redis connectivity (if configured)

        // Check NATS connectivity (if configured)

        // Self health
        checks.insert(
            "self".to_string(),
            serde_json::json!({
                "healthy": true,
                "type": "self",
                "service": "gateway"
            }),
        );

        checks
    }
}

pub async fn readiness_check() -> Result<()> {
    // This would check if the service is ready to accept traffic
    // e.g., all critical dependencies are healthy
    Ok(())
}

pub async fn liveness_check() -> Result<()> {
    // This would check if the service is alive
    // e.g., not deadlocked, not OOM
    Ok(())
}
