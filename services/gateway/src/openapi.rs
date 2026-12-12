use std::sync::Arc;
use utoipa::openapi::OpenApi;

#[derive(Clone)]
pub struct OpenApiSpec {
    spec: Arc<OpenApi>,
}

impl OpenApiSpec {
    pub fn new() -> Self {
        let spec = Self::build_spec();
        Self {
            spec: Arc::new(spec),
        }
    }

    pub fn get(&self) -> OpenApi {
        (*self.spec).clone()
    }

    fn build_spec() -> OpenApi {
        use std::collections::BTreeMap;
        use utoipa::openapi::{
            Components, Contact, Info, License, MediaType, ObjectBuilder, Operation, PathItem,
            Paths, RefOr, Required, Response, Responses, Schema, Server,
        };

        let mut components = Components::new();

        // Add security schemes
        components.add_security_scheme(
            "bearer_auth",
            utoipa::openapi::security::SecurityScheme::Http(
                utoipa::openapi::security::Http::new(
                    utoipa::openapi::security::HttpAuthScheme::Bearer,
                )
                .with_bearer_format("JWT"),
            ),
        );

        // Add API key security scheme
        components.add_security_scheme(
            "api_key",
            utoipa::openapi::security::SecurityScheme::ApiKey(
                utoipa::openapi::security::ApiKey::new(
                    utoipa::openapi::security::ApiKeyIn::Header,
                    "X-API-Key",
                ),
            ),
        );

        let info = Info::new("Airline API Gateway", "1.0.0")
            .description(Some("AI-Native Airline Inventory Management API Gateway"))
            .contact(Some(
                Contact::new()
                    .name(Some("Airline IT Team"))
                    .email(Some("it@airline.com")),
            ))
            .license(Some(
                License::new("Proprietary").url(Some("https://airline.com/license")),
            ));

        let servers = vec![
            Server::new("/").description(Some("Current host")),
            Server::new("https://api.airline.com").description(Some("Production")),
        ];

        let paths = Paths::new();
        // Paths would be auto-generated from routes using utoipa::path macros
        // For now, return a basic spec

        OpenApi::builder()
            .info(info)
            .servers(servers)
            .components(Some(components))
            .paths(paths)
            .build()
    }
}
