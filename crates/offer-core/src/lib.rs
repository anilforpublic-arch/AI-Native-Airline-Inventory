//! Offer Core - Shared offer models
//! PRD §3.3, §5.2.6

pub mod offer;
pub mod component;
pub mod error;

pub use offer::{Offer, OfferStatus, OfferCreate, OfferComponentCreate};
pub use component::{OfferComponent, OfferComponentType, FlightComponent, AncillaryComponent, BundleComponent};
pub use error::{OfferError, Result};