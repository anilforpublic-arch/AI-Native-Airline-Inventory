//! Order Core - Shared order models
//! PRD §3.4, §5.2.7

pub mod order;
pub mod passenger;
pub mod error;
pub mod payment;

pub use order::{Order, OrderStatus, OrderCreate, ItineraryLeg, ItineraryLegCreate, PassengerCreate};
pub use passenger::{Passenger, PassengerDocumentType};
pub use payment::{PaymentGateway, MockPaymentGateway, MockPaymentRequest, MockPaymentResponse, PaymentStatus, OrderPaymentStatus};
pub use error::{OrderError, Result};