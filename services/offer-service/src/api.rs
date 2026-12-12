//! Offer Service API types
//! PRD §3.3, §4.6.4

use chrono::{DateTime, Utc};
use offer_core::{FlightComponent, OfferComponentType, OfferCreate, OfferStatus};
use rules_engine::RuleDomain;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Offer response
#[derive(Debug, Serialize)]
pub struct OfferResponse {
    pub id: Uuid,
    pub offer_id: String,
    pub customer_id: Option<Uuid>,
    pub shopping_session_id: Option<Uuid>,
    pub total_price: f64,
    pub currency: String,
    /// Ordered itinerary legs (1..n); always present, `[]` for legacy offers.
    pub itinerary_legs: Vec<FlightComponent>,
    pub components: Vec<OfferComponentResponse>,
    pub validity_expires_at: DateTime<Utc>,
    pub status: OfferStatus,
    pub ai_personalization_score: Option<f64>,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl OfferResponse {
    pub fn from_offer(offer: &crate::store::OfferRecord) -> Self {
        Self {
            id: offer.offer.id,
            offer_id: offer.offer.offer_id.clone(),
            customer_id: offer.offer.customer_id,
            shopping_session_id: offer.offer.shopping_session_id,
            total_price: offer.offer.total_price,
            currency: offer.offer.currency.clone(),
            itinerary_legs: offer.offer.itinerary_legs.clone(),
            components: offer
                .offer
                .components
                .iter()
                .map(OfferComponentResponse::from_component)
                .collect(),
            validity_expires_at: offer.offer.validity_expires_at,
            status: offer.offer.status,
            ai_personalization_score: offer.offer.ai_personalization_score,
            version: offer.offer.version,
            created_at: offer.offer.created_at,
            updated_at: offer.offer.updated_at,
        }
    }
}

/// Offer component response
#[derive(Debug, Serialize)]
pub struct OfferComponentResponse {
    pub id: Uuid,
    pub component_type: OfferComponentType,
    pub product_code: String,
    pub product_name: String,
    pub quantity: u32,
    pub price: f64,
    pub currency: String,
    pub attributes: BTreeMap<String, serde_json::Value>,
    /// 0-based position in `itinerary_legs` this component belongs to;
    /// null when untied (whole itinerary) or on legacy offers.
    pub leg_index: Option<usize>,
    /// Flight fields — set on generated per-leg flight components, null
    /// otherwise (including legacy single-flight components).
    pub flight_id: Option<Uuid>,
    pub flight_number: Option<String>,
    pub departure_date: Option<DateTime<Utc>>,
    pub origin: Option<String>,
    pub destination: Option<String>,
    pub cabin: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl OfferComponentResponse {
    pub fn from_component(component: &offer_core::OfferComponent) -> Self {
        Self {
            id: component.id,
            component_type: component.component_type,
            product_code: component.product_code.clone(),
            product_name: component.product_name.clone(),
            quantity: component.quantity,
            price: component.price,
            currency: component.currency.clone(),
            attributes: component.attributes.clone(),
            leg_index: component.leg_index,
            flight_id: component.flight_id,
            flight_number: component.flight_number.clone(),
            departure_date: component.departure_date,
            origin: component.origin.clone(),
            destination: component.destination.clone(),
            cabin: component.cabin.clone(),
            created_at: component.created_at,
        }
    }
}

/// Offer page for pagination
#[derive(Debug, Serialize)]
pub struct OfferPage {
    pub items: Vec<OfferResponse>,
    pub next_cursor: Option<String>,
}

/// Offer list query parameters
#[derive(Debug, Deserialize)]
pub struct OfferListQuery {
    pub cursor: Option<String>,
    pub limit: Option<u32>,
    pub customer_id: Option<Uuid>,
    pub status: Option<OfferStatus>,
    pub shopping_session_id: Option<Uuid>,
}

/// Offer creation request
pub type OfferCreateRequest = OfferCreate;

/// Offer update request
#[derive(Debug, Deserialize)]
pub struct OfferUpdateRequest {
    pub status: Option<OfferStatus>,
    pub ai_personalization_score: Option<f64>,
    pub version: i64,
}

/// Offer pricing request
#[derive(Debug, Deserialize)]
pub struct OfferPriceRequest {
    pub customer_id: Option<Uuid>,
    pub loyalty_tier: Option<String>,
    pub corporate_contract_id: Option<Uuid>,
    pub channel: Option<String>,
}

/// Offer pricing response
#[derive(Debug, Serialize)]
pub struct OfferPriceResponse {
    pub offer_id: Uuid,
    pub total_price: f64,
    pub currency: String,
    pub component_prices: Vec<ComponentPrice>,
    pub applied_rules: Vec<AppliedRule>,
    pub valid_until: DateTime<Utc>,
}

/// Component price breakdown
#[derive(Debug, Serialize)]
pub struct ComponentPrice {
    pub component_id: Uuid,
    pub product_code: String,
    pub base_price: f64,
    pub adjusted_price: f64,
    pub currency: String,
    pub modifiers: Vec<PriceModifier>,
}

/// Price modifier from rule
#[derive(Debug, Serialize)]
pub struct PriceModifier {
    pub rule_id: Uuid,
    pub rule_name: String,
    pub modifier_type: String,
    pub value: f64,
}

/// Applied rule info
#[derive(Debug, Serialize)]
pub struct AppliedRule {
    pub rule_id: Uuid,
    pub rule_name: String,
    pub domain: RuleDomain,
    pub priority: i32,
}

/// Offer acceptance request
#[derive(Debug, Deserialize)]
pub struct OfferAcceptRequest {
    pub customer_id: Uuid,
    pub passenger_details: Vec<PassengerDetailRequest>,
}

/// Passenger detail for order creation
#[derive(Debug, Deserialize)]
pub struct PassengerDetailRequest {
    pub first_name: String,
    pub last_name: String,
    pub date_of_birth: Option<chrono::NaiveDate>,
    pub document_type: Option<String>,
    pub document_number: Option<String>,
    pub nationality: Option<String>,
    pub loyalty_number: Option<String>,
    pub loyalty_tier: Option<String>,
}

/// Offer acceptance response (returns hold info)
#[derive(Debug, Serialize)]
pub struct OfferAcceptResponse {
    pub hold_id: Uuid,
    pub offer_id: Uuid,
    pub expires_at: DateTime<Utc>,
    pub status: String,
}

/// Error response
#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
}
