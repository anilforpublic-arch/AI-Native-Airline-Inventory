//! Offer Core - Shared offer models
//! PRD §3.3, §5.2.6

pub mod component;
pub mod error;
pub mod offer;

pub use component::{
    AncillaryComponent, BundleComponent, FlightComponent, OfferComponent, OfferComponentType,
};
pub use error::{OfferError, Result};
pub use offer::{validate_offer_create, Offer, OfferComponentCreate, OfferCreate, OfferStatus};
