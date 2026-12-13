//! Order Core errors

use thiserror::Error;

/// Result type for order operations
pub type Result<T> = std::result::Result<T, OrderError>;

/// Order-related errors
#[derive(Debug, Error)]
pub enum OrderError {
    #[error("Order not found: {0}")]
    NotFound(uuid::Uuid),

    #[error("Order ID already exists: {0}")]
    DuplicateOrderId(String),

    #[error("Invalid status transition from {from:?} to {to:?}")]
    InvalidStatusTransition {
        from: crate::order::OrderStatus,
        to: crate::order::OrderStatus,
    },

    #[error("Order not in valid state for operation: {0:?}")]
    InvalidState(crate::order::OrderStatus),

    #[error("Hold not found: {0}")]
    HoldNotFound(uuid::Uuid),

    #[error("Hold expired: {0}")]
    HoldExpired(chrono::DateTime<chrono::Utc>),

    #[error("Payment failed: {0}")]
    PaymentFailed(String),

    #[error("Payment not found: {0}")]
    PaymentNotFound(String),

    #[error("Insufficient inventory for order")]
    InsufficientInventory,

    #[error("Validation error: {0}")]
    Validation(String),

    #[error("Forbidden: {0}")]
    Forbidden(String),

    #[error("Internal error: {0}")]
    Internal(String),
}

impl From<serde_json::Error> for OrderError {
    fn from(err: serde_json::Error) -> Self {
        OrderError::Internal(err.to_string())
    }
}

impl From<offer_core::error::OfferError> for OrderError {
    fn from(err: offer_core::error::OfferError) -> Self {
        OrderError::Internal(err.to_string())
    }
}
