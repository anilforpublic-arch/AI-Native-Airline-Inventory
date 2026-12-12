//! Payment types
//! PRD §3.4.1, §3.4.3

use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::OrderError;

/// Payment gateway trait
#[async_trait::async_trait]
pub trait PaymentGateway: Send + Sync {
    async fn authorize(&self, req: MockPaymentRequest) -> Result<MockPaymentResponse, OrderError>;
    async fn capture(&self, authorization_id: &str) -> Result<MockPaymentResponse, OrderError>;
    async fn refund(
        &self,
        payment_id: &str,
        amount: f64,
    ) -> Result<MockPaymentResponse, OrderError>;
}

/// Mock payment request
#[derive(Debug, Deserialize)]
pub struct MockPaymentRequest {
    pub order_id: Uuid,
    pub amount: f64,
    pub currency: String,
    pub payment_method: String,
    pub customer_id: Option<Uuid>,
}

/// Mock payment response
#[derive(Debug, Serialize)]
pub struct MockPaymentResponse {
    pub authorization_id: String,
    pub payment_id: Option<String>,
    pub status: PaymentStatus,
    pub authorized_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
}

/// Payment status
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaymentStatus {
    Pending,
    Authorized,
    Captured,
    Failed,
    Refunded,
}

/// Order payment status
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderPaymentStatus {
    Pending,
    Authorized,
    Paid,
    Failed,
    Refunded,
}

/// Mock payment gateway implementation
pub struct MockPaymentGateway;

impl MockPaymentGateway {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl PaymentGateway for MockPaymentGateway {
    async fn authorize(&self, req: MockPaymentRequest) -> Result<MockPaymentResponse, OrderError> {
        // Simulate payment authorization
        let auth_id = format!("auth_{}", Uuid::new_v4());
        let payment_id = Some(format!("pay_{}", Uuid::new_v4()));

        Ok(MockPaymentResponse {
            authorization_id: auth_id,
            payment_id,
            status: PaymentStatus::Authorized,
            authorized_at: Utc::now(),
            expires_at: Some(Utc::now() + TimeDelta::hours(24)),
        })
    }

    async fn capture(&self, authorization_id: &str) -> Result<MockPaymentResponse, OrderError> {
        Ok(MockPaymentResponse {
            authorization_id: authorization_id.to_string(),
            payment_id: Some(format!("pay_{}", Uuid::new_v4())),
            status: PaymentStatus::Captured,
            authorized_at: Utc::now(),
            expires_at: None,
        })
    }

    async fn refund(
        &self,
        payment_id: &str,
        _amount: f64,
    ) -> Result<MockPaymentResponse, OrderError> {
        Ok(MockPaymentResponse {
            authorization_id: payment_id.to_string(),
            payment_id: Some(payment_id.to_string()),
            status: PaymentStatus::Refunded,
            authorized_at: Utc::now(),
            expires_at: None,
        })
    }
}
