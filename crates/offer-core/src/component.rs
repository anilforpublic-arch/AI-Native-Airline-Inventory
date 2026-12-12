//! Offer component types
//! PRD §3.3, §5.2.6

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Offer component type
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OfferComponentType {
    Flight,
    Ancillary,
    Bundle,
}

/// Base offer component
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfferComponent {
    pub id: Uuid,
    pub component_type: OfferComponentType,
    pub product_code: String,
    pub product_name: String,
    pub quantity: u32,
    pub price: f64,
    pub currency: String,
    pub attributes: BTreeMap<String, serde_json::Value>,
    pub created_at: DateTime<Utc>,
}

impl OfferComponent {
    pub fn new_flight(
        product_code: String,
        product_name: String,
        price: f64,
        currency: String,
        attributes: BTreeMap<String, serde_json::Value>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            component_type: OfferComponentType::Flight,
            product_code,
            product_name,
            quantity: 1,
            price,
            currency,
            attributes,
            created_at: Utc::now(),
        }
    }

    pub fn new_ancillary(
        product_code: String,
        product_name: String,
        quantity: u32,
        price: f64,
        currency: String,
        attributes: BTreeMap<String, serde_json::Value>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            component_type: OfferComponentType::Ancillary,
            product_code,
            product_name,
            quantity,
            price,
            currency,
            attributes,
            created_at: Utc::now(),
        }
    }

    pub fn new_bundle(
        product_code: String,
        product_name: String,
        price: f64,
        currency: String,
        attributes: BTreeMap<String, serde_json::Value>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            component_type: OfferComponentType::Bundle,
            product_code,
            product_name,
            quantity: 1,
            price,
            currency,
            attributes,
            created_at: Utc::now(),
        }
    }
}

/// Flight-specific component data
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FlightComponent {
    pub flight_id: Uuid,
    pub flight_number: String,
    pub departure_date: DateTime<Utc>,
    pub origin: String,
    pub destination: String,
    pub cabin: String,
    pub attribute_combination: BTreeMap<String, String>,
}

/// Ancillary-specific component data
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AncillaryComponent {
    pub capacity_cap: Option<u32>,
}

/// Bundle-specific component data
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleComponent {
    pub child_products: Vec<String>,
}
