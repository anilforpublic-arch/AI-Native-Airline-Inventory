use thiserror::Error;

pub type Result<T> = std::result::Result<T, InventoryError>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InventoryError {
    #[error(
        "capacity invariant violated: bucket capacities sum to {sum}, exceeds cabin_total {total}"
    )]
    CapacityInvariant { sum: u32, total: u32 },

    #[error(
        "insufficient availability in cabin {cabin}: requested {requested}, sellable {available}"
    )]
    InsufficientAvailability {
        cabin: String,
        requested: u32,
        available: u32,
    },

    #[error("unknown cabin '{0}' for flight {1}")]
    UnknownCabin(String, String),

    #[error("inventory record not found: {0}")]
    RecordNotFound(String),

    #[error("hold not found: {0}")]
    HoldNotFound(String),

    #[error("hold {id} is not active (status: {status})")]
    HoldNotActive { id: String, status: String },

    #[error("invariant violation: {0}")]
    InvariantViolation(String),
}
