//! Offer Core errors

use thiserror::Error;

/// Result type for offer operations
pub type Result<T> = std::result::Result<T, OfferError>;

/// Offer-related errors
#[derive(Debug, Error)]
pub enum OfferError {
    #[error("Offer not found: {0}")]
    NotFound(uuid::Uuid),

    #[error("Offer ID already exists: {0}")]
    DuplicateOfferId(String),

    #[error("Invalid status transition from {from:?} to {to:?}")]
    InvalidStatusTransition {
        from: crate::offer::OfferStatus,
        to: crate::offer::OfferStatus,
    },

    #[error("Offer expired at {0}")]
    Expired(chrono::DateTime<chrono::Utc>),

    #[error("Offer not in valid state for operation: {0:?}")]
    InvalidState(crate::offer::OfferStatus),

    #[error("Component not found at index: {0}")]
    ComponentNotFound(usize),

    #[error("Product not found: {0}")]
    ProductNotFound(String),

    #[error("Insufficient inventory for product: {0}")]
    InsufficientInventory(String),

    #[error("Validation error: {0}")]
    Validation(String),

    #[error("Internal error: {0}")]
    Internal(String),
}

impl From<serde_json::Error> for OfferError {
    fn from(err: serde_json::Error) -> Self {
        OfferError::Internal(err.to_string())
    }
}

impl From<rules_engine::error::RulesEngineError> for OfferError {
    fn from(err: rules_engine::error::RulesEngineError) -> Self {
        OfferError::Internal(err.to_string())
    }
}
