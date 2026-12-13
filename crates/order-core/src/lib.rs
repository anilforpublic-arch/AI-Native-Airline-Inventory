//! Order Core - Shared order models
//! PRD §3.4, §5.2.7

pub mod error;
pub mod order;
pub mod passenger;
pub mod payment;

pub use error::{OrderError, Result};
pub use order::{
    ItineraryLeg, ItineraryLegCreate, Order, OrderCreate, OrderItem, OrderOffer, OrderStatus,
    PassengerCreate,
};
pub use passenger::{Passenger, PassengerDocumentType};
pub use payment::{
    MockPaymentGateway, MockPaymentRequest, MockPaymentResponse, OrderPaymentStatus,
    PaymentGateway, PaymentStatus,
};
