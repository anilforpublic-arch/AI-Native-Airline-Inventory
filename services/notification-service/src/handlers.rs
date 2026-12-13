use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use notification_core::{
    Channel, CreateTemplateRequest, ListQuery, Notification, NotificationStatus, RenderedTemplate,
    SendNotificationRequest, Template,
};
use std::collections::HashMap;

use crate::store::{AppState, StoreError};

fn error_response(status: StatusCode, code: &str, message: impl std::fmt::Display) -> Response {
    (
        status,
        Json(serde_json::json!({
            "code": code,
            "message": message.to_string()
        })),
    )
        .into_response()
}

fn map_store_error(err: StoreError) -> Response {
    match err {
        StoreError::TemplateNotFound(_) => {
            error_response(StatusCode::NOT_FOUND, "template_not_found", err)
        }
        StoreError::NotificationNotFound(_) => {
            error_response(StatusCode::NOT_FOUND, "notification_not_found", err)
        }
        StoreError::InvalidChannel(_) => {
            error_response(StatusCode::BAD_REQUEST, "invalid_channel", err)
        }
        StoreError::ValidationError(_) => {
            error_response(StatusCode::BAD_REQUEST, "validation_error", err)
        }
        StoreError::Internal(_) => {
            error_response(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", err)
        }
    }
}

/// Render template with payload
fn render_notification_template(
    template: &Template,
    payload: &HashMap<String, String>,
) -> Result<RenderedTemplate, notification_core::NotificationError> {
    notification_core::render_full_template(template.subject.as_deref(), &template.body, payload)
}

/// POST /v1/templates — create a new notification template
pub async fn create_template(
    State(state): State<AppState>,
    Json(req): Json<CreateTemplateRequest>,
) -> Response {
    // Basic validation
    if req.name.trim().is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "validation_error",
            "template name must not be empty",
        );
    }
    if req.body.trim().is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "validation_error",
            "template body must not be empty",
        );
    }
    // Email templates should have a subject
    if req.channel == Channel::Email && req.subject.as_deref().unwrap_or("").trim().is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "validation_error",
            "email templates require a subject",
        );
    }

    match state.store.create_template(req).await {
        Ok(template) => (StatusCode::CREATED, Json(template)).into_response(),
        Err(err) => map_store_error(err),
    }
}

/// GET /v1/templates — list templates with pagination and filtering
pub async fn list_templates(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> Response {
    match state.store.list_templates(&query).await {
        Ok(templates) => {
            let has_more = templates.len() == query.limit.unwrap_or(50).clamp(1, 500) as usize;
            let next_cursor = if has_more {
                let offset: i64 = query
                    .cursor
                    .as_deref()
                    .and_then(|c| c.parse().ok())
                    .unwrap_or(0);
                Some((offset + query.limit.unwrap_or(50)).to_string())
            } else {
                None
            };
            Json(serde_json::json!({
                "items": templates,
                "next_cursor": next_cursor
            }))
            .into_response()
        }
        Err(err) => map_store_error(err),
    }
}

/// GET /v1/templates/{id} — get a single template
pub async fn get_template(State(state): State<AppState>, Path(id): Path<uuid::Uuid>) -> Response {
    match state.store.get_template(id).await {
        Ok(Some(template)) => Json(template).into_response(),
        Ok(None) => error_response(
            StatusCode::NOT_FOUND,
            "template_not_found",
            format!("template {} not found", id),
        ),
        Err(err) => map_store_error(err),
    }
}

/// POST /v1/notifications — send a notification
pub async fn send_notification(
    State(state): State<AppState>,
    Json(req): Json<SendNotificationRequest>,
) -> Response {
    // Validate request
    if req.to.trim().is_empty() {
        return error_response(
            StatusCode::BAD_REQUEST,
            "validation_error",
            "recipient 'to' must not be empty",
        );
    }

    // Get template
    let template = match state.store.get_template(req.template_id).await {
        Ok(Some(t)) => t,
        Ok(None) => {
            return error_response(
                StatusCode::NOT_FOUND,
                "template_not_found",
                format!("template {} not found", req.template_id),
            );
        }
        Err(err) => return map_store_error(err),
    };

    // Verify channel matches template
    if template.channel != req.channel {
        return error_response(
            StatusCode::BAD_REQUEST,
            "validation_error",
            format!(
                "template channel '{}' does not request channel '{}'",
                template.channel, req.channel
            ),
        );
    }

    // Render template
    let rendered = match render_notification_template(&template, &req.payload) {
        Ok(r) => r,
        Err(err) => {
            return error_response(StatusCode::BAD_REQUEST, "template_rendering_failed", err);
        }
    };

    // Create notification record with pending status
    let notification = match state.store.create_notification(req, rendered).await {
        Ok(n) => n,
        Err(err) => return map_store_error(err),
    };

    // For the email stub channel: validate, render, log with status "sent"
    // In a real implementation, this would call an actual email delivery service
    let final_notification = match state
        .store
        .update_notification_status(notification.id, NotificationStatus::Sent, None)
        .await
    {
        Ok(n) => n,
        Err(err) => return map_store_error(err),
    };

    (StatusCode::CREATED, Json(final_notification)).into_response()
}

/// GET /v1/notifications — list notifications with pagination and filtering
pub async fn list_notifications(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> Response {
    match state.store.list_notifications(&query).await {
        Ok(notifications) => {
            let has_more = notifications.len() == query.limit.unwrap_or(50).clamp(1, 500) as usize;
            let next_cursor = if has_more {
                let offset: i64 = query
                    .cursor
                    .as_deref()
                    .and_then(|c| c.parse().ok())
                    .unwrap_or(0);
                Some((offset + query.limit.unwrap_or(50)).to_string())
            } else {
                None
            };
            Json(serde_json::json!({
                "items": notifications,
                "next_cursor": next_cursor
            }))
            .into_response()
        }
        Err(err) => map_store_error(err),
    }
}

/// GET /v1/notifications/{id} — get a single notification
pub async fn get_notification(
    State(state): State<AppState>,
    Path(id): Path<uuid::Uuid>,
) -> Response {
    match state.store.get_notification(id).await {
        Ok(Some(notification)) => Json(notification).into_response(),
        Ok(None) => error_response(
            StatusCode::NOT_FOUND,
            "notification_not_found",
            format!("notification {} not found", id),
        ),
        Err(err) => map_store_error(err),
    }
}

/// Health check
pub async fn health() -> Response {
    Json(serde_json::json!({ "status": "ok" })).into_response()
}

/// Liveness probe
pub async fn healthz() -> Response {
    Json(serde_json::json!({ "status": "alive" })).into_response()
}

/// Readiness probe
pub async fn readyz() -> Response {
    Json(serde_json::json!({ "status": "ready" })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{Request, StatusCode},
        Router,
    };
    use notification_core::{Channel, CreateTemplateRequest, SendNotificationRequest};
    use std::collections::HashMap;
    use tower::ServiceExt;

    #[tokio::test]
    async fn test_create_template_validation() {
        let state = AppState::memory();
        let app = Router::new()
            .route("/v1/templates", axum::routing::post(create_template))
            .with_state(state);

        // Missing name
        let req = CreateTemplateRequest {
            name: "".to_string(),
            channel: Channel::Email,
            subject: Some("Test".to_string()),
            body: "Hello {{name}}".to_string(),
        };
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/templates")
                    .header("Content-Type", "application/json")
                    .body(Body::from(serde_json::to_string(&req).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        // Missing body
        let req = CreateTemplateRequest {
            name: "test".to_string(),
            channel: Channel::Email,
            subject: Some("Test".to_string()),
            body: "".to_string(),
        };
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/templates")
                    .header("Content-Type", "application/json")
                    .body(Body::from(serde_json::to_string(&req).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        // Email without subject
        let req = CreateTemplateRequest {
            name: "test".to_string(),
            channel: Channel::Email,
            subject: None,
            body: "Hello {{name}}".to_string(),
        };
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/templates")
                    .header("Content-Type", "application/json")
                    .body(Body::from(serde_json::to_string(&req).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn test_send_notification_missing_to() {
        let state = AppState::memory();
        let app = Router::new()
            .route("/v1/notifications", axum::routing::post(send_notification))
            .with_state(state);

        let req = SendNotificationRequest {
            channel: Channel::Email,
            template_id: uuid::Uuid::new_v4(),
            to: "".to_string(),
            payload: HashMap::new(),
        };
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/notifications")
                    .header("Content-Type", "application/json")
                    .body(Body::from(serde_json::to_string(&req).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn test_create_and_list_templates() {
        let state = AppState::memory();
        let app = Router::new()
            .route(
                "/v1/templates",
                axum::routing::get(list_templates).post(create_template),
            )
            .with_state(state);

        // Create template
        let req = CreateTemplateRequest {
            name: "welcome_email".to_string(),
            channel: Channel::Email,
            subject: Some("Welcome {{name}}".to_string()),
            body: "Hello {{name}}, welcome to {{company}}!".to_string(),
        };
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/templates")
                    .header("Content-Type", "application/json")
                    .body(Body::from(serde_json::to_string(&req).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let template: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let template_id = template["id"].as_str().unwrap();

        // List templates
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/v1/templates")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let result: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let items = result["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["name"], "welcome_email");
        assert_eq!(items[0]["channel"], "email");
    }

    #[tokio::test]
    async fn test_get_template() {
        let state = AppState::memory();
        let app = Router::new()
            .route(
                "/v1/templates",
                axum::routing::get(list_templates).post(create_template),
            )
            .route("/v1/templates/{id}", axum::routing::get(get_template))
            .with_state(state);

        // Create template
        let req = CreateTemplateRequest {
            name: "welcome_email".to_string(),
            channel: Channel::Email,
            subject: Some("Welcome {{name}}".to_string()),
            body: "Hello {{name}}, welcome to {{company}}!".to_string(),
        };
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/templates")
                    .header("Content-Type", "application/json")
                    .body(Body::from(serde_json::to_string(&req).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let template: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let template_id = template["id"].as_str().unwrap();

        // Get template by ID
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(&format!("/v1/templates/{}", template_id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let template: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(template["name"], "welcome_email");
        assert_eq!(template["subject"], "Welcome {{name}}");
        assert_eq!(template["body"], "Hello {{name}}, welcome to {{company}}!");
    }

    #[tokio::test]
    async fn test_send_notification_with_template_rendering() {
        let state = AppState::memory();
        let app = Router::new()
            .route("/v1/templates", axum::routing::post(create_template))
            .route("/v1/notifications", axum::routing::post(send_notification))
            .with_state(state);

        // Create template
        let req = CreateTemplateRequest {
            name: "welcome_email".to_string(),
            channel: Channel::Email,
            subject: Some("Welcome {{name}}".to_string()),
            body: "Hello {{name}}, welcome to {{company}}!".to_string(),
        };
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/templates")
                    .header("Content-Type", "application/json")
                    .body(Body::from(serde_json::to_string(&req).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let template: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let template_id = template["id"].as_str().unwrap();

        // Send notification
        let mut payload = HashMap::new();
        payload.insert("name".to_string(), "John".to_string());
        payload.insert("company".to_string(), "Acme Inc".to_string());

        let req = SendNotificationRequest {
            channel: Channel::Email,
            template_id: uuid::Uuid::parse_str(template_id).unwrap(),
            to: "john@example.com".to_string(),
            payload,
        };
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/notifications")
                    .header("Content-Type", "application/json")
                    .body(Body::from(serde_json::to_string(&req).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let notification: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(notification["status"], "sent");
        assert_eq!(notification["to"], "john@example.com");
        assert_eq!(notification["subject"], "Welcome John");
        assert_eq!(notification["body"], "Hello John, welcome to Acme Inc!");
    }

    #[tokio::test]
    async fn test_list_notifications_with_filters() {
        let state = AppState::memory();
        let app = Router::new()
            .route("/v1/templates", axum::routing::post(create_template))
            .route(
                "/v1/notifications",
                axum::routing::get(list_notifications).post(send_notification),
            )
            .with_state(state);

        // Create template
        let req = CreateTemplateRequest {
            name: "welcome_email".to_string(),
            channel: Channel::Email,
            subject: Some("Welcome {{name}}".to_string()),
            body: "Hello {{name}}!".to_string(),
        };
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/templates")
                    .header("Content-Type", "application/json")
                    .body(Body::from(serde_json::to_string(&req).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let template: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let template_id = template["id"].as_str().unwrap();

        // Send multiple notifications
        for i in 1..=3 {
            let mut payload = HashMap::new();
            payload.insert("name".to_string(), format!("User{}", i));

            let req = SendNotificationRequest {
                channel: Channel::Email,
                template_id: uuid::Uuid::parse_str(template_id).unwrap(),
                to: format!("user{}@example.com", i),
                payload,
            };
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/notifications")
                        .header("Content-Type", "application/json")
                        .body(Body::from(serde_json::to_string(&req).unwrap()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::CREATED);
        }

        // List notifications
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/v1/notifications")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let result: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let items = result["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);

        // Filter by status
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/v1/notifications?status=sent")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let result: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let items = result["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);

        // Filter by channel
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/v1/notifications?channel=email")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let result: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let items = result["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);
    }

    #[tokio::test]
    async fn test_get_notification() {
        let state = AppState::memory();
        let app = Router::new()
            .route("/v1/templates", axum::routing::post(create_template))
            .route("/v1/notifications", axum::routing::post(send_notification))
            .route(
                "/v1/notifications/{id}",
                axum::routing::get(get_notification),
            )
            .with_state(state);

        // Create template
        let req = CreateTemplateRequest {
            name: "welcome_email".to_string(),
            channel: Channel::Email,
            subject: Some("Welcome {{name}}".to_string()),
            body: "Hello {{name}}!".to_string(),
        };
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/templates")
                    .header("Content-Type", "application/json")
                    .body(Body::from(serde_json::to_string(&req).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let template: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let template_id = template["id"].as_str().unwrap();

        // Send notification
        let mut payload = HashMap::new();
        payload.insert("name".to_string(), "John".to_string());

        let req = SendNotificationRequest {
            channel: Channel::Email,
            template_id: uuid::Uuid::parse_str(template_id).unwrap(),
            to: "john@example.com".to_string(),
            payload,
        };
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/notifications")
                    .header("Content-Type", "application/json")
                    .body(Body::from(serde_json::to_string(&req).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let notification: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let notification_id = notification["id"].as_str().unwrap();

        // Get notification by ID
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(&format!("/v1/notifications/{}", notification_id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let notification: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(notification["id"], notification_id);
        assert_eq!(notification["status"], "sent");
        assert_eq!(notification["to"], "john@example.com");
        assert_eq!(notification["subject"], "Welcome John");
        assert_eq!(notification["body"], "Hello John!");
    }

    #[tokio::test]
    async fn test_health_endpoints() {
        let state = AppState::memory();
        let app = Router::new()
            .route("/health", axum::routing::get(health))
            .route("/healthz", axum::routing::get(healthz))
            .route("/readyz", axum::routing::get(readyz))
            .with_state(state);

        // Test /health
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["status"], "ok");

        // Test /healthz
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/healthz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["status"], "alive");

        // Test /readyz
        let response = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/readyz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["status"], "ready");
    }
}
