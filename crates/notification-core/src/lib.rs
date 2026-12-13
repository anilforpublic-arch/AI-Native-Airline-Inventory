//! notification-core — Domain types, errors, and channel trait for notifications.
//!
//! This crate provides the core domain types for the notification service:
//! - Notification status and channel enums
//! - Template and notification structs
//! - Channel trait for delivery implementations
//! - Template rendering with {{variable}} substitution

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use thiserror::Error;
use uuid::Uuid;

/// Notification delivery channel
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Email,
    Sms,
    Push,
}

impl std::fmt::Display for Channel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Channel::Email => write!(f, "email"),
            Channel::Sms => write!(f, "sms"),
            Channel::Push => write!(f, "push"),
        }
    }
}

impl std::str::FromStr for Channel {
    type Err = NotificationError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "email" => Ok(Channel::Email),
            "sms" => Ok(Channel::Sms),
            "push" => Ok(Channel::Push),
            _ => Err(NotificationError::InvalidChannel(s.to_string())),
        }
    }
}

/// Notification delivery status
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotificationStatus {
    Pending,
    Sent,
    Failed,
}

impl std::fmt::Display for NotificationStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotificationStatus::Pending => write!(f, "pending"),
            NotificationStatus::Sent => write!(f, "sent"),
            NotificationStatus::Failed => write!(f, "failed"),
        }
    }
}

impl std::str::FromStr for NotificationStatus {
    type Err = NotificationError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "pending" => Ok(NotificationStatus::Pending),
            "sent" => Ok(NotificationStatus::Sent),
            "failed" => Ok(NotificationStatus::Failed),
            _ => Err(NotificationError::InvalidStatus(s.to_string())),
        }
    }
}

/// Core notification domain error
#[derive(Debug, Error)]
pub enum NotificationError {
    #[error("template not found: {0}")]
    TemplateNotFound(Uuid),

    #[error("notification not found: {0}")]
    NotificationNotFound(Uuid),

    #[error("invalid channel: {0}")]
    InvalidChannel(String),

    #[error("invalid status: {0}")]
    InvalidStatus(String),

    #[error("template rendering failed: {0}")]
    TemplateRenderingFailed(String),

    #[error("channel error: {0}")]
    ChannelError(String),

    #[error("validation error: {0}")]
    ValidationError(String),

    #[error("internal error: {0}")]
    Internal(String),
}

/// Notification template stored in the database
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Template {
    pub id: Uuid,
    pub name: String,
    pub channel: Channel,
    pub subject: Option<String>, // Only for email
    pub body: String,            // Template with {{variable}} placeholders
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Request to create a new template
#[derive(Debug, Serialize, Deserialize)]
pub struct CreateTemplateRequest {
    pub name: String,
    pub channel: Channel,
    pub subject: Option<String>,
    pub body: String,
}

/// Request to send a notification
#[derive(Debug, Serialize, Deserialize)]
pub struct SendNotificationRequest {
    pub channel: Channel,
    pub template_id: Uuid,
    pub to: String, // Email address, phone number, or device token
    pub payload: HashMap<String, String>, // Variables for template substitution
}

/// Notification log entry
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Notification {
    pub id: Uuid,
    pub channel: Channel,
    pub template_id: Uuid,
    pub to: String,
    pub subject: Option<String>, // Rendered subject (for email)
    pub body: String,            // Rendered body
    pub status: NotificationStatus,
    pub error_message: Option<String>,
    pub created_at: DateTime<Utc>,
    pub sent_at: Option<DateTime<Utc>>,
}

/// Pagination parameters for list queries
#[derive(Debug, Deserialize, Default)]
pub struct ListQuery {
    pub cursor: Option<String>,
    pub limit: Option<i64>,
    pub status: Option<NotificationStatus>,
    pub channel: Option<Channel>,
}

/// Rendered template output
#[derive(Debug, Clone)]
pub struct RenderedTemplate {
    pub subject: Option<String>,
    pub body: String,
}

/// Trait for notification delivery channels
///
/// Implementations should handle the actual delivery (e.g., SMTP for email).
/// The stub implementation validates, renders, and logs with status `sent`.
#[async_trait]
pub trait NotificationChannel: Send + Sync {
    /// The channel type this implementation handles
    fn channel_type(&self) -> Channel;

    /// Send a notification
    ///
    /// Returns the rendered template on success, or an error.
    /// The caller is responsible for persisting the notification log.
    async fn send(&self, to: &str, template: &RenderedTemplate) -> Result<(), NotificationError>;
}

/// Simple template renderer using {{variable}} substitution
pub fn render_template(
    template: &str,
    payload: &HashMap<String, String>,
) -> Result<String, NotificationError> {
    let mut result = template.to_string();

    for (key, value) in payload {
        let placeholder = format!("{{{{{}}}}}", key);
        result = result.replace(&placeholder, value);
    }

    // Check for unreplaced placeholders
    if result.contains("{{") && result.contains("}}") {
        // Find the first unreplaced placeholder for error message
        if let Some(start) = result.find("{{") {
            if let Some(end) = result[start..].find("}}") {
                let var = &result[start + 2..start + end];
                return Err(NotificationError::TemplateRenderingFailed(format!(
                    "unreplaced template variable: {{{{{}}}}}",
                    var
                )));
            }
        }
    }

    Ok(result)
}

/// Render a full template with subject and body
pub fn render_full_template(
    subject: Option<&str>,
    body: &str,
    payload: &HashMap<String, String>,
) -> Result<RenderedTemplate, NotificationError> {
    let rendered_subject = subject.map(|s| render_template(s, payload)).transpose()?;
    let rendered_body = render_template(body, payload)?;
    Ok(RenderedTemplate {
        subject: rendered_subject,
        body: rendered_body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn test_render_template_basic() {
        let template = "Hello {{name}}, welcome to {{company}}!";
        let mut payload = HashMap::new();
        payload.insert("name".to_string(), "John".to_string());
        payload.insert("company".to_string(), "Acme Inc".to_string());

        let result = render_template(template, &payload).unwrap();
        assert_eq!(result, "Hello John, welcome to Acme Inc!");
    }

    #[test]
    fn test_render_template_missing_variable() {
        let template = "Hello {{name}}, welcome to {{company}}!";
        let mut payload = HashMap::new();
        payload.insert("name".to_string(), "John".to_string());
        // Missing "company"

        let result = render_template(template, &payload);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("unreplaced template variable"));
    }

    #[test]
    fn test_render_template_empty_payload() {
        let template = "Hello world!";
        let payload = HashMap::new();

        let result = render_template(template, &payload).unwrap();
        assert_eq!(result, "Hello world!");
    }

    #[test]
    fn test_render_full_template_with_subject() {
        let subject = "Welcome {{name}}";
        let body = "Hello {{name}}, thanks for joining {{company}}!";
        let mut payload = HashMap::new();
        payload.insert("name".to_string(), "John".to_string());
        payload.insert("company".to_string(), "Acme Inc".to_string());

        let rendered = render_full_template(Some(subject), body, &payload).unwrap();
        assert_eq!(rendered.subject, Some("Welcome John".to_string()));
        assert_eq!(rendered.body, "Hello John, thanks for joining Acme Inc!");
    }

    #[test]
    fn test_render_full_template_without_subject() {
        let body = "Hello {{name}}!";
        let mut payload = HashMap::new();
        payload.insert("name".to_string(), "John".to_string());

        let rendered = render_full_template(None, body, &payload).unwrap();
        assert_eq!(rendered.subject, None);
        assert_eq!(rendered.body, "Hello John!");
    }

    #[test]
    fn test_channel_from_str() {
        assert_eq!("email".parse::<Channel>().unwrap(), Channel::Email);
        assert_eq!("sms".parse::<Channel>().unwrap(), Channel::Sms);
        assert_eq!("push".parse::<Channel>().unwrap(), Channel::Push);
        assert_eq!("EMAIL".parse::<Channel>().unwrap(), Channel::Email);
        assert!("invalid".parse::<Channel>().is_err());
    }

    #[test]
    fn test_channel_display() {
        assert_eq!(Channel::Email.to_string(), "email");
        assert_eq!(Channel::Sms.to_string(), "sms");
        assert_eq!(Channel::Push.to_string(), "push");
    }

    #[test]
    fn test_notification_status_display() {
        assert_eq!(NotificationStatus::Pending.to_string(), "pending");
        assert_eq!(NotificationStatus::Sent.to_string(), "sent");
        assert_eq!(NotificationStatus::Failed.to_string(), "failed");
    }
}
