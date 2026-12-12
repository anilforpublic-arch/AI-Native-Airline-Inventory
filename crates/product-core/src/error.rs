use thiserror::Error;

pub type Result<T> = std::result::Result<T, ProductError>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProductError {
    #[error("product not found: {0}")]
    NotFound(String),
    
    #[error("product code already exists: {0}")]
    CodeExists(String),
    
    #[error("invalid product category: {0}")]
    InvalidCategory(String),
    
    #[error("invalid lifecycle state: {0}")]
    InvalidLifecycle(String),
    
    #[error("version conflict: expected {expected}, got {actual}")]
    VersionConflict { expected: i64, actual: i64 },
    
    #[error("ancillary requires capacity_cap")]
    MissingCapacityCap,
    
    #[error("fare cannot have capacity_cap")]
    FareCannotHaveCapacityCap,
    
    #[error("attribute validation failed: {0}")]
    AttributeValidation(String),
    
    #[error("internal error: {0}")]
    Internal(String),
}
