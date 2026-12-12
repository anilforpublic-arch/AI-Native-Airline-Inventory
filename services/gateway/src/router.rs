use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;

#[derive(Clone)]
pub struct ServiceRouter {
    pub services: HashMap<String, ServiceConfig>,
    pub default_timeout: std::time::Duration,
}

#[derive(Clone, Debug)]
pub struct ServiceConfig {
    pub name: String,
    pub base_url: String,
    pub routes: Vec<RouteConfig>,
    pub health_check_path: String,
}

#[derive(Clone, Debug)]
pub struct RouteConfig {
    pub path_prefix: String,
    pub service_name: String,
    pub strip_prefix: bool,
}

impl ServiceRouter {
    pub fn from_env() -> Result<Self> {
        let mut services = HashMap::new();

        // Product Service
        services.insert(
            "product-service".to_string(),
            ServiceConfig {
                name: "product-service".to_string(),
                base_url: std::env::var("PRODUCT_SERVICE_URL")
                    .unwrap_or_else(|_| "http://localhost:8001".to_string()),
                routes: vec![RouteConfig {
                    path_prefix: "/v1/products".to_string(),
                    service_name: "product-service".to_string(),
                    strip_prefix: false,
                }],
                health_check_path: "/health".to_string(),
            },
        );

        // Inventory Service
        services.insert(
            "inventory-service".to_string(),
            ServiceConfig {
                name: "inventory-service".to_string(),
                base_url: std::env::var("INVENTORY_SERVICE_URL")
                    .unwrap_or_else(|_| "http://localhost:8002".to_string()),
                routes: vec![
                    RouteConfig {
                        path_prefix: "/v1/inventory".to_string(),
                        service_name: "inventory-service".to_string(),
                        strip_prefix: false,
                    },
                    RouteConfig {
                        path_prefix: "/v1/flights".to_string(),
                        service_name: "inventory-service".to_string(),
                        strip_prefix: false,
                    },
                    RouteConfig {
                        path_prefix: "/v1/holds".to_string(),
                        service_name: "inventory-service".to_string(),
                        strip_prefix: false,
                    },
                    RouteConfig {
                        path_prefix: "/v1/od".to_string(),
                        service_name: "inventory-service".to_string(),
                        strip_prefix: false,
                    },
                ],
                health_check_path: "/health".to_string(),
            },
        );

        // Offer Service
        services.insert(
            "offer-service".to_string(),
            ServiceConfig {
                name: "offer-service".to_string(),
                base_url: std::env::var("OFFER_SERVICE_URL")
                    .unwrap_or_else(|_| "http://localhost:8003".to_string()),
                routes: vec![RouteConfig {
                    path_prefix: "/v1/offers".to_string(),
                    service_name: "offer-service".to_string(),
                    strip_prefix: false,
                }],
                health_check_path: "/health".to_string(),
            },
        );

        // Order Service
        services.insert(
            "order-service".to_string(),
            ServiceConfig {
                name: "order-service".to_string(),
                base_url: std::env::var("ORDER_SERVICE_URL")
                    .unwrap_or_else(|_| "http://localhost:8004".to_string()),
                routes: vec![
                    RouteConfig {
                        path_prefix: "/v1/orders".to_string(),
                        service_name: "order-service".to_string(),
                        strip_prefix: false,
                    },
                    RouteConfig {
                        path_prefix: "/v1/payments".to_string(),
                        service_name: "order-service".to_string(),
                        strip_prefix: false,
                    },
                ],
                health_check_path: "/health".to_string(),
            },
        );

        // Rules Service
        services.insert(
            "rules-service".to_string(),
            ServiceConfig {
                name: "rules-service".to_string(),
                base_url: std::env::var("RULES_SERVICE_URL")
                    .unwrap_or_else(|_| "http://localhost:8005".to_string()),
                routes: vec![RouteConfig {
                    path_prefix: "/v1/rules".to_string(),
                    service_name: "rules-service".to_string(),
                    strip_prefix: false,
                }],
                health_check_path: "/health".to_string(),
            },
        );

        // AI/ML Service
        services.insert(
            "ai-service".to_string(),
            ServiceConfig {
                name: "ai-service".to_string(),
                base_url: std::env::var("AI_SERVICE_URL")
                    .unwrap_or_else(|_| "http://localhost:8006".to_string()),
                routes: vec![
                    RouteConfig {
                        path_prefix: "/v1/forecasts".to_string(),
                        service_name: "ai-service".to_string(),
                        strip_prefix: false,
                    },
                    RouteConfig {
                        path_prefix: "/v1/od-forecasts".to_string(),
                        service_name: "ai-service".to_string(),
                        strip_prefix: false,
                    },
                    RouteConfig {
                        path_prefix: "/v1/ai/recommendations".to_string(),
                        service_name: "ai-service".to_string(),
                        strip_prefix: false,
                    },
                ],
                health_check_path: "/health".to_string(),
            },
        );

        // Agent Service (Phase 2)
        services.insert(
            "agent-service".to_string(),
            ServiceConfig {
                name: "agent-service".to_string(),
                base_url: std::env::var("AGENT_SERVICE_URL")
                    .unwrap_or_else(|_| "http://localhost:8007".to_string()),
                routes: vec![RouteConfig {
                    path_prefix: "/v1/agent".to_string(),
                    service_name: "agent-service".to_string(),
                    strip_prefix: false,
                }],
                health_check_path: "/health".to_string(),
            },
        );

        Ok(Self {
            services,
            default_timeout: std::time::Duration::from_secs(30),
        })
    }

    pub fn route(&self, path: &str) -> Option<&ServiceConfig> {
        for service in self.services.values() {
            for route in &service.routes {
                if path.starts_with(&route.path_prefix) {
                    return Some(service);
                }
            }
        }
        None
    }

    pub fn get_service_url(&self, path: &str) -> Option<String> {
        self.route(path).map(|s| s.base_url.clone())
    }

    pub async fn check_all_health(&self) -> HashMap<String, bool> {
        let mut results = HashMap::new();
        for (name, service) in &self.services {
            let url = format!("{}{}", service.base_url, service.health_check_path);
            let healthy = reqwest::get(&url)
                .await
                .map(|resp| resp.status().is_success())
                .unwrap_or(false);
            results.insert(name.clone(), healthy);
        }
        results
    }
}
