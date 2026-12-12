/// Order Service API types
/// PRD §3.4, §4.6.5

use chrono::{DateTime, Utc};
use order_core::{
    ItineraryLeg, ItineraryLegCreate, OrderItem, OrderOffer, OrderPaymentStatus, OrderStatus,
    PassengerCreate,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Order response
#[derive(Debug, Serialize)]
pub struct OrderResponse {
    pub id: Uuid,
    pub order_id: String,
    pub offer_id: Option<Uuid>,
    pub hold_id: Option<Uuid>,
    pub itinerary_legs: Vec<ItineraryLegResponse>,
    pub order_items: Vec<OrderItemResponse>,
    pub order_offers: Vec<OrderOfferResponse>,
    pub customer_id: Option<Uuid>,
    pub total_amount: f64,
    pub currency: String,
    pub status: OrderStatus,
    pub payment_status: OrderPaymentStatus,
    pub ticket_number: Option<String>,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub passengers: Vec<PassengerResponse>,
}

impl OrderResponse {
    pub fn from_order(
        order: &crate::store::OrderRecord,
        passengers: Vec<crate::store::PassengerRecord>,
    ) -> Self {
        Self {
            id: order.order.id,
            order_id: order.order.order_id.clone(),
            offer_id: order.order.offer_id,
            hold_id: order.order.hold_id,
            itinerary_legs: order
                .order
                .itinerary_legs
                .iter()
                .map(ItineraryLegResponse::from_leg)
                .collect(),
            order_items: order
                .order
                .order_items
                .iter()
                .map(OrderItemResponse::from_item)
                .collect(),
            order_offers: order
                .order
                .order_offers
                .iter()
                .map(OrderOfferResponse::from_offer)
                .collect(),
            customer_id: order.order.customer_id,
            total_amount: order.order.total_amount,
            currency: order.order.currency.clone(),
            status: order.order.status,
            payment_status: order.order.payment_status,
            ticket_number: order.order.ticket_number.clone(),
            version: order.order.version,
            created_at: order.order.created_at,
            updated_at: order.order.updated_at,
            passengers: passengers
                .iter()
                .map(PassengerResponse::from_passenger)
                .collect(),
        }
    }
}

/// Order item response
#[derive(Debug, Serialize)]
pub struct OrderItemResponse {
    pub id: Uuid,
    pub order_id: Uuid,
    pub item_type: String,
    pub product_id: Option<Uuid>,
    pub description: String,
    pub unit_amount: f64,
    pub quantity: i32,
    pub amount: f64,
    pub currency: String,
    pub metadata: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl OrderItemResponse {
    pub fn from_item(item: &OrderItem) -> Self {
        Self {
            id: item.id,
            order_id: item.order_id,
            item_type: item.item_type.clone(),
            product_id: item.product_id,
            description: item.description.clone(),
            unit_amount: item.unit_amount,
            quantity: item.quantity,
            amount: item.amount,
            currency: item.currency.clone(),
            metadata: item.metadata.clone(),
            created_at: item.created_at,
            updated_at: item.updated_at,
        }
    }
}

/// Order offer response
#[derive(Debug, Serialize)]
pub struct OrderOfferResponse {
    pub id: Uuid,
    pub order_id: Uuid,
    pub offer_id: Uuid,
    pub amount: f64,
    pub currency: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl OrderOfferResponse {
    pub fn from_offer(offer: &OrderOffer) -> Self {
        Self {
            id: offer.id,
            order_id: offer.order_id,
            offer_id: offer.offer_id,
            amount: offer.amount,
            currency: offer.currency.clone(),
            created_at: offer.created_at,
            updated_at: offer.updated_at,
        }
    }
}

/// Itinerary leg response
#[derive(Debug, Serialize)]
pub struct ItineraryLegResponse {
    pub flight_id: Uuid,
    pub flight_number: String,
    pub departure_date: DateTime<Utc>,
    pub origin: String,
    pub destination: String,
    pub cabin: String,
    pub attribute_combination: BTreeMap<String, String>,
    pub seat_hold_id: Option<Uuid>,
}

impl ItineraryLegResponse {
    pub fn from_leg(leg: &ItineraryLeg) -> Self {
        Self {
            flight_id: leg.flight_id,
            flight_number: leg.flight_number.clone(),
            departure_date: leg.departure_date,
            origin: leg.origin.clone(),
            destination: leg.destination.clone(),
            cabin: leg.cabin.clone(),
            attribute_combination: leg.attribute_combination.clone(),
            seat_hold_id: leg.seat_hold_id,
        }
    }
}

/// Passenger response
#[derive(Debug, Serialize)]
pub struct PassengerResponse {
    pub id: Uuid,
    pub order_id: Uuid,
    pub first_name: String,
    pub last_name: String,
    pub date_of_birth: Option<chrono::NaiveDate>,
    pub document_type: Option<String>,
    pub document_number: Option<String>,
    pub nationality: Option<String>,
    pub loyalty_number: Option<String>,
    pub loyalty_tier: Option<String>,
}

impl PassengerResponse {
    pub fn from_passenger(passenger: &crate::store::PassengerRecord) -> Self {
        Self {
            id: passenger.id,
            order_id: passenger.order_id,
            first_name: passenger.first_name.clone(),
            last_name: passenger.last_name.clone(),
            date_of_birth: passenger.date_of_birth,
            document_type: passenger
                .document_type
                .as_ref()
                .map(|d| format!("{:?}", d).to_lowercase()),
            document_number: passenger.document_number.clone(),
            nationality: passenger.nationality.clone(),
            loyalty_number: passenger.loyalty_number.clone(),
            loyalty_tier: passenger.loyalty_tier.clone(),
        }
    }
}

/// Order page for pagination
#[derive(Debug, Serialize)]
pub struct OrderPage {
    pub items: Vec<OrderResponse>,
    pub next_cursor: Option<String>,
}

/// Order list query parameters
#[derive(Debug, Deserialize)]
pub struct OrderListQuery {
    pub cursor: Option<String>,
    pub limit: Option<u32>,
    pub customer_id: Option<Uuid>,
    pub status: Option<OrderStatus>,
    pub payment_status: Option<OrderPaymentStatus>,
    pub offer_id: Option<Uuid>,
    pub hold_id: Option<Uuid>,
}

/// Order creation request (from accepted offer)
#[derive(Debug, Deserialize)]
pub struct OrderCreateRequest {
    pub order_id: String,
    pub offer_id: Uuid,
    pub hold_id: Uuid,
    pub itinerary_legs: Vec<ItineraryLegCreate>,
    pub customer_id: Option<Uuid>,
    pub total_amount: f64,
    pub currency: String,
    pub passengers: Vec<PassengerCreate>,
    #[serde(default)]
    pub order_items: Vec<OrderItemCreate>,
    #[serde(default)]
    pub order_offers: Vec<OrderOfferCreate>,
}

/// Order item creation request
#[derive(Debug, Deserialize)]
pub struct OrderItemCreate {
    pub item_type: String,
    pub product_id: Option<Uuid>,
    pub description: String,
    pub unit_amount: f64,
    pub quantity: i32,
    pub amount: f64,
    pub currency: String,
    #[serde(default)]
    pub metadata: serde_json::Value,
}

/// Order offer creation request
#[derive(Debug, Deserialize)]
pub struct OrderOfferCreate {
    pub offer_id: Uuid,
    pub amount: f64,
    pub currency: String,
}

/// Order update request
#[derive(Debug, Deserialize)]
pub struct OrderUpdateRequest {
    pub status: Option<OrderStatus>,
    pub payment_status: Option<OrderPaymentStatus>,
    pub ticket_number: Option<String>,
    pub version: i64,
}

/// Servicing request - change order (rebooking, date change, cabin upgrade)
#[derive(Debug, Deserialize)]
pub struct OrderChangeRequest {
    pub order_id: Uuid,
    pub new_itinerary_legs: Vec<ItineraryLegCreate>,
    pub reason: String,
    pub version: i64,
}

/// Servicing request - cancel order
#[derive(Debug, Deserialize)]
pub struct OrderCancelRequest {
    pub order_id: Uuid,
    pub customer_id: Uuid,
    pub reason: String,
    pub version: i64,
}

/// Servicing request - refund order
#[derive(Debug, Deserialize)]
pub struct OrderRefundRequest {
    pub order_id: Uuid,
    pub customer_id: Uuid,
    pub amount: Option<f64>, // None = full refund
    pub reason: String,
    pub version: i64,
}

/// Servicing request - add ancillary to existing order
#[derive(Debug, Deserialize)]
pub struct OrderAddAncillaryRequest {
    pub order_id: Uuid,
    pub product_code: String,
    pub quantity: u32,
    pub version: i64,
}

/// Mock payment authorization request
#[derive(Debug, Deserialize)]
pub struct MockPaymentAuthorizeRequest {
    pub order_id: Uuid,
    pub payment_method: String,
}

/// Mock payment authorization response
#[derive(Debug, Serialize)]
pub struct MockPaymentAuthorizeResponse {
    pub order_id: Uuid,
    pub authorization_id: String,
    pub payment_id: String,
    pub status: String,
    pub authorized_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// Servicing response
#[derive(Debug, Serialize)]
pub struct ServicingResponse {
    pub order_id: Uuid,
    pub new_status: OrderStatus,
    pub new_payment_status: OrderPaymentStatus,
    pub message: String,
}

/// Error response
#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
}