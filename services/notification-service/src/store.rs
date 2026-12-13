use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{migrate::Migrator, FromRow, PgPool};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

use notification_core::{
    Channel, CreateTemplateRequest, ListQuery, Notification, NotificationStatus, RenderedTemplate,
    SendNotificationRequest, Template,
};

/// Row type for notification_templates
#[derive(Debug, FromRow)]
struct TemplateRow {
    id: Uuid,
    name: String,
    channel: String,
    subject: Option<String>,
    body: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

/// Row type for notifications
#[derive(Debug, FromRow)]
struct NotificationRow {
    id: Uuid,
    channel: String,
    template_id: Uuid,
    to: String,
    subject: Option<String>,
    body: String,
    status: String,
    error_message: Option<String>,
    created_at: DateTime<Utc>,
    sent_at: Option<DateTime<Utc>>,
}

/// Migrations embedded at compile time
static MIGRATOR: Migrator = sqlx::migrate!("../../migrations");

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("template not found: {0}")]
    TemplateNotFound(Uuid),

    #[error("notification not found: {0}")]
    NotificationNotFound(Uuid),

    #[error("invalid channel: {0}")]
    InvalidChannel(String),

    #[error("validation error: {0}")]
    ValidationError(String),

    #[error("storage error: {0}")]
    Internal(String),
}

impl From<sqlx::Error> for StoreError {
    fn from(err: sqlx::Error) -> Self {
        StoreError::Internal(err.to_string())
    }
}

impl From<notification_core::NotificationError> for StoreError {
    fn from(err: notification_core::NotificationError) -> Self {
        match err {
            notification_core::NotificationError::TemplateNotFound(id) => {
                StoreError::TemplateNotFound(id)
            }
            notification_core::NotificationError::NotificationNotFound(id) => {
                StoreError::NotificationNotFound(id)
            }
            notification_core::NotificationError::InvalidChannel(s) => {
                StoreError::InvalidChannel(s)
            }
            notification_core::NotificationError::ValidationError(s) => {
                StoreError::ValidationError(s)
            }
            _ => StoreError::Internal(err.to_string()),
        }
    }
}

/// In-memory template storage
#[derive(Debug, Clone)]
struct MemoryTemplate {
    id: Uuid,
    name: String,
    channel: Channel,
    subject: Option<String>,
    body: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

/// In-memory notification storage
#[derive(Debug, Clone)]
struct MemoryNotification {
    id: Uuid,
    channel: Channel,
    template_id: Uuid,
    to: String,
    subject: Option<String>,
    body: String,
    status: NotificationStatus,
    error_message: Option<String>,
    created_at: DateTime<Utc>,
    sent_at: Option<DateTime<Utc>>,
}

impl From<MemoryTemplate> for Template {
    fn from(t: MemoryTemplate) -> Self {
        Template {
            id: t.id,
            name: t.name,
            channel: t.channel,
            subject: t.subject,
            body: t.body,
            created_at: t.created_at,
            updated_at: t.updated_at,
        }
    }
}

impl From<MemoryNotification> for Notification {
    fn from(n: MemoryNotification) -> Self {
        Notification {
            id: n.id,
            channel: n.channel,
            template_id: n.template_id,
            to: n.to,
            subject: n.subject,
            body: n.body,
            status: n.status,
            error_message: n.error_message,
            created_at: n.created_at,
            sent_at: n.sent_at,
        }
    }
}

pub struct MemoryStore {
    templates: Mutex<BTreeMap<Uuid, MemoryTemplate>>,
    notifications: Mutex<BTreeMap<Uuid, MemoryNotification>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self {
            templates: Mutex::new(BTreeMap::new()),
            notifications: Mutex::new(BTreeMap::new()),
        }
    }
}

impl Default for MemoryStore {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
pub trait NotificationStore: Send + Sync {
    // Template operations
    async fn create_template(&self, req: CreateTemplateRequest) -> Result<Template, StoreError>;
    async fn get_template(&self, id: Uuid) -> Result<Option<Template>, StoreError>;
    async fn list_templates(&self, query: &ListQuery) -> Result<Vec<Template>, StoreError>;

    // Notification operations
    async fn create_notification(
        &self,
        req: SendNotificationRequest,
        rendered: RenderedTemplate,
    ) -> Result<Notification, StoreError>;
    async fn get_notification(&self, id: Uuid) -> Result<Option<Notification>, StoreError>;
    async fn list_notifications(&self, query: &ListQuery) -> Result<Vec<Notification>, StoreError>;
    async fn update_notification_status(
        &self,
        id: Uuid,
        status: NotificationStatus,
        error_message: Option<String>,
    ) -> Result<Notification, StoreError>;
}

#[async_trait]
impl NotificationStore for MemoryStore {
    async fn create_template(&self, req: CreateTemplateRequest) -> Result<Template, StoreError> {
        let id = Uuid::new_v4();
        let now = Utc::now();
        let template = MemoryTemplate {
            id,
            name: req.name,
            channel: req.channel,
            subject: req.subject,
            body: req.body,
            created_at: now,
            updated_at: now,
        };
        self.templates.lock().unwrap().insert(id, template.clone());
        Ok(template.into())
    }

    async fn get_template(&self, id: Uuid) -> Result<Option<Template>, StoreError> {
        Ok(self
            .templates
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .map(|t| t.into()))
    }

    async fn list_templates(&self, query: &ListQuery) -> Result<Vec<Template>, StoreError> {
        let mut templates: Vec<Template> = self
            .templates
            .lock()
            .unwrap()
            .values()
            .cloned()
            .map(|t| t.into())
            .collect();

        // Filter by channel
        if let Some(channel) = query.channel {
            templates.retain(|t| t.channel == channel);
        }

        // Sort by created_at desc (newest first)
        templates.sort_by_key(|t| std::cmp::Reverse(t.created_at));

        // Pagination
        let limit = query.limit.unwrap_or(50).clamp(1, 500) as usize;
        let offset: usize = query
            .cursor
            .as_deref()
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);

        let end = (offset + limit).min(templates.len());
        if offset >= templates.len() {
            return Ok(Vec::new());
        }

        Ok(templates[offset..end].to_vec())
    }

    async fn create_notification(
        &self,
        req: SendNotificationRequest,
        rendered: RenderedTemplate,
    ) -> Result<Notification, StoreError> {
        let id = Uuid::new_v4();
        let now = Utc::now();

        // Validate template exists
        if self
            .templates
            .lock()
            .unwrap()
            .get(&req.template_id)
            .is_none()
        {
            return Err(StoreError::TemplateNotFound(req.template_id));
        }

        let notification = MemoryNotification {
            id,
            channel: req.channel,
            template_id: req.template_id,
            to: req.to,
            subject: rendered.subject,
            body: rendered.body,
            status: NotificationStatus::Pending,
            error_message: None,
            created_at: now,
            sent_at: None,
        };

        self.notifications
            .lock()
            .unwrap()
            .insert(id, notification.clone());
        Ok(notification.into())
    }

    async fn get_notification(&self, id: Uuid) -> Result<Option<Notification>, StoreError> {
        Ok(self
            .notifications
            .lock()
            .unwrap()
            .get(&id)
            .cloned()
            .map(|n| n.into()))
    }

    async fn list_notifications(&self, query: &ListQuery) -> Result<Vec<Notification>, StoreError> {
        let mut notifications: Vec<Notification> = self
            .notifications
            .lock()
            .unwrap()
            .values()
            .cloned()
            .map(|n| n.into())
            .collect();

        // Filter by status
        if let Some(status) = query.status {
            notifications.retain(|n| n.status == status);
        }

        // Filter by channel
        if let Some(channel) = query.channel {
            notifications.retain(|n| n.channel == channel);
        }

        // Sort by created_at desc (newest first)
        notifications.sort_by_key(|n| std::cmp::Reverse(n.created_at));

        // Pagination
        let limit = query.limit.unwrap_or(50).clamp(1, 500) as usize;
        let offset: usize = query
            .cursor
            .as_deref()
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);

        let end = (offset + limit).min(notifications.len());
        if offset >= notifications.len() {
            return Ok(Vec::new());
        }

        Ok(notifications[offset..end].to_vec())
    }

    async fn update_notification_status(
        &self,
        id: Uuid,
        status: NotificationStatus,
        error_message: Option<String>,
    ) -> Result<Notification, StoreError> {
        let mut notifications = self.notifications.lock().unwrap();
        let notification = notifications
            .get_mut(&id)
            .ok_or(StoreError::NotificationNotFound(id))?;

        notification.status = status;
        notification.error_message = error_message;
        if status == NotificationStatus::Sent {
            notification.sent_at = Some(Utc::now());
        }

        Ok(notification.clone().into())
    }
}

/// PostgreSQL store implementation
pub struct PostgresStore {
    pool: PgPool,
}

impl PostgresStore {
    pub async fn connect(url: &str) -> Result<Self, StoreError> {
        let pool = PgPool::connect(url)
            .await
            .map_err(|e| StoreError::Internal(format!("connect failed: {e}")))?;

        let store = Self { pool };
        store.run_migrations().await?;
        Ok(store)
    }

    async fn run_migrations(&self) -> Result<(), StoreError> {
        MIGRATOR
            .run(&self.pool)
            .await
            .map_err(|e| StoreError::Internal(format!("migration failed: {e}")))?;
        Ok(())
    }
}

#[async_trait]
impl NotificationStore for PostgresStore {
    async fn create_template(&self, req: CreateTemplateRequest) -> Result<Template, StoreError> {
        let id = Uuid::new_v4();
        let now = Utc::now();

        sqlx::query(
            r#"
            INSERT INTO notification_templates (id, name, channel, subject, body, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7)
            "#,
        )
        .bind(id)
        .bind(&req.name)
        .bind(req.channel.to_string())
        .bind(&req.subject)
        .bind(&req.body)
        .bind(now)
        .bind(now)
        .execute(&self.pool)
        .await?;

        Ok(Template {
            id,
            name: req.name,
            channel: req.channel,
            subject: req.subject,
            body: req.body,
            created_at: now,
            updated_at: now,
        })
    }

    async fn get_template(&self, id: Uuid) -> Result<Option<Template>, StoreError> {
        let row = sqlx::query_as::<_, TemplateRow>(
            r#"
            SELECT id, name, channel, subject, body, created_at, updated_at
            FROM notification_templates WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|r| Template {
            id: r.id,
            name: r.name,
            channel: r.channel.parse().unwrap(),
            subject: r.subject,
            body: r.body,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }))
    }

    async fn list_templates(&self, query: &ListQuery) -> Result<Vec<Template>, StoreError> {
        let limit = query.limit.unwrap_or(50).clamp(1, 500);
        let offset: i64 = query
            .cursor
            .as_deref()
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);

        let channel_filter = query.channel.map(|c| c.to_string());

        let rows: Vec<TemplateRow> = sqlx::query_as::<_, TemplateRow>(
            r#"
            SELECT id, name, channel, subject, body, created_at, updated_at
            FROM notification_templates
            WHERE ($1::text IS NULL OR channel = $1)
            ORDER BY created_at DESC
            OFFSET $2 LIMIT $3
            "#,
        )
        .bind(channel_filter)
        .bind(offset)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| Template {
                id: r.id,
                name: r.name,
                channel: r.channel.parse().unwrap(),
                subject: r.subject,
                body: r.body,
                created_at: r.created_at,
                updated_at: r.updated_at,
            })
            .collect())
    }

    async fn create_notification(
        &self,
        req: SendNotificationRequest,
        rendered: RenderedTemplate,
    ) -> Result<Notification, StoreError> {
        let id = Uuid::new_v4();
        let now = Utc::now();

        // Validate template exists
        let template_exists: bool = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM notification_templates WHERE id = $1)",
        )
        .bind(req.template_id)
        .fetch_one(&self.pool)
        .await?;

        if !template_exists {
            return Err(StoreError::TemplateNotFound(req.template_id));
        }

        sqlx::query(
            r#"
            INSERT INTO notifications (id, channel, template_id, "to", subject, body, status, error_message, created_at, sent_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            "#,
        )
        .bind(id)
        .bind(req.channel.to_string())
        .bind(req.template_id)
        .bind(&req.to)
        .bind(&rendered.subject)
        .bind(&rendered.body)
        .bind(NotificationStatus::Pending.to_string())
        .bind(None::<String>)
        .bind(now)
        .bind(None::<DateTime<Utc>>)
        .execute(&self.pool)
        .await?;

        Ok(Notification {
            id,
            channel: req.channel,
            template_id: req.template_id,
            to: req.to,
            subject: rendered.subject,
            body: rendered.body,
            status: NotificationStatus::Pending,
            error_message: None,
            created_at: now,
            sent_at: None,
        })
    }

    async fn get_notification(&self, id: Uuid) -> Result<Option<Notification>, StoreError> {
        let row = sqlx::query_as::<_, NotificationRow>(
            r#"
            SELECT id, channel, template_id, "to", subject, body, status, error_message, created_at, sent_at
            FROM notifications WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|r| Notification {
            id: r.id,
            channel: r.channel.parse().unwrap(),
            template_id: r.template_id,
            to: r.to,
            subject: r.subject,
            body: r.body,
            status: r.status.parse().unwrap(),
            error_message: r.error_message,
            created_at: r.created_at,
            sent_at: r.sent_at,
        }))
    }

    async fn list_notifications(&self, query: &ListQuery) -> Result<Vec<Notification>, StoreError> {
        let limit = query.limit.unwrap_or(50).clamp(1, 500);
        let offset: i64 = query
            .cursor
            .as_deref()
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);

        let status_filter = query.status.map(|s| s.to_string());
        let channel_filter = query.channel.map(|c| c.to_string());

        let rows: Vec<NotificationRow> = sqlx::query_as::<_, NotificationRow>(
            r#"
            SELECT id, channel, template_id, "to", subject, body, status, error_message, created_at, sent_at
            FROM notifications
            WHERE ($1::text IS NULL OR status = $1)
              AND ($2::text IS NULL OR channel = $2)
            ORDER BY created_at DESC
            OFFSET $3 LIMIT $4
            "#,
        )
        .bind(status_filter)
        .bind(channel_filter)
        .bind(offset)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| Notification {
                id: r.id,
                channel: r.channel.parse().unwrap(),
                template_id: r.template_id,
                to: r.to,
                subject: r.subject,
                body: r.body,
                status: r.status.parse().unwrap(),
                error_message: r.error_message,
                created_at: r.created_at,
                sent_at: r.sent_at,
            })
            .collect())
    }

    async fn update_notification_status(
        &self,
        id: Uuid,
        status: NotificationStatus,
        error_message: Option<String>,
    ) -> Result<Notification, StoreError> {
        let sent_at = if status == NotificationStatus::Sent {
            Some(Utc::now())
        } else {
            None
        };

        sqlx::query(
            r#"
            UPDATE notifications
            SET status = $2, error_message = $3, sent_at = $4
            WHERE id = $1
            "#,
        )
        .bind(id)
        .bind(status.to_string())
        .bind(error_message)
        .bind(sent_at)
        .execute(&self.pool)
        .await?;

        self.get_notification(id)
            .await?
            .ok_or(StoreError::NotificationNotFound(id))
    }
}

#[derive(Clone)]
pub struct AppState {
    pub store: Arc<dyn NotificationStore>,
    pub postgres: Option<Arc<PostgresStore>>,
}

impl AppState {
    pub fn memory() -> Self {
        Self {
            store: Arc::new(MemoryStore::new()),
            postgres: None,
        }
    }

    pub async fn postgres(url: &str) -> Result<Self, StoreError> {
        let store = PostgresStore::connect(url).await?;
        let postgres = Arc::new(store);
        Ok(Self {
            store: postgres.clone(),
            postgres: Some(postgres),
        })
    }
}
