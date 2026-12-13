//! Order entity and related types
//! PRD §3.4, §5.2.7

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::error::{OrderError, Result};
use crate::payment::OrderPaymentStatus;

/// Order status — canonical set (decision Q11: union of PRD §3.4.3 diagram and §5.2.7 enum)
/// PRD §3.4.3, §5.2.7
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderStatus {
    Created,           // Hold active
    PaymentAuthorized, // Mock payment authorized
    Ticketed,          // Ticket issued
    CheckedIn,
    Boarded,
    Flown,
    Closed,
    Cancelled,
    Refunded,
    Voided,
    Expired, // Payment/hold window elapsed before authorization
    Failed,  // Payment declined
}

impl OrderStatus {
    pub fn can_transition_to(&self, new: OrderStatus) -> bool {
        match (self, new) {
            // Created (hold active) -> Payment flow
            (OrderStatus::Created, OrderStatus::PaymentAuthorized) => true,
            (OrderStatus::Created, OrderStatus::Cancelled) => true,
            (OrderStatus::Created, OrderStatus::Refunded) => true,
            (OrderStatus::Created, OrderStatus::Expired) => true,

            // Payment authorized -> Ticketed
            (OrderStatus::PaymentAuthorized, OrderStatus::Ticketed) => true,
            (OrderStatus::PaymentAuthorized, OrderStatus::Failed) => true, // Payment failed
            (OrderStatus::PaymentAuthorized, OrderStatus::Cancelled) => true,
            (OrderStatus::PaymentAuthorized, OrderStatus::Expired) => true,

            // Ticketed -> Flight operations
            (OrderStatus::Ticketed, OrderStatus::CheckedIn) => true,
            (OrderStatus::Ticketed, OrderStatus::Cancelled) => true,
            (OrderStatus::Ticketed, OrderStatus::Refunded) => true,
            (OrderStatus::Ticketed, OrderStatus::Voided) => true,

            // Checked in -> Boarded
            (OrderStatus::CheckedIn, OrderStatus::Boarded) => true,
            (OrderStatus::CheckedIn, OrderStatus::Cancelled) => true,

            // Boarded -> Flown
            (OrderStatus::Boarded, OrderStatus::Flown) => true,

            // Flown -> Closed
            (OrderStatus::Flown, OrderStatus::Closed) => true,

            // Refund/Cancel/Void terminal branches -> Closed
            (OrderStatus::Refunded, OrderStatus::Closed) => true,
            (OrderStatus::Cancelled, OrderStatus::Closed) => true,
            (OrderStatus::Voided, OrderStatus::Closed) => true,

            _ => false,
        }
    }
}

/// Itinerary leg for multi-leg orders
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItineraryLeg {
    pub flight_id: Uuid,
    pub flight_number: String,
    pub departure_date: DateTime<Utc>,
    pub origin: String,
    pub destination: String,
    pub cabin: String,
    pub attribute_combination: BTreeMap<String, String>,
    pub seat_hold_id: Option<Uuid>,
}

/// Order entity
/// PRD §5.2.7
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Order {
    pub id: Uuid,
    pub order_id: String,
    pub offer_id: Option<Uuid>,
    pub hold_id: Option<Uuid>,
    pub itinerary_legs: Vec<ItineraryLeg>,
    pub order_items: Vec<OrderItem>,
    pub order_offers: Vec<OrderOffer>,
    pub customer_id: Option<Uuid>,
    pub total_amount: f64,
    pub currency: String,
    pub status: OrderStatus,
    pub payment_status: OrderPaymentStatus,
    pub ticket_number: Option<String>,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Order {
    pub fn new(
        order_id: String,
        offer_id: Option<Uuid>,
        hold_id: Option<Uuid>,
        itinerary_legs: Vec<ItineraryLeg>,
        order_items: Vec<OrderItem>,
        order_offers: Vec<OrderOffer>,
        customer_id: Option<Uuid>,
        total_amount: f64,
        currency: String,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            order_id,
            offer_id,
            hold_id,
            itinerary_legs,
            order_items,
            order_offers,
            customer_id,
            total_amount,
            currency,
            status: OrderStatus::Created,
            payment_status: OrderPaymentStatus::Pending,
            ticket_number: None,
            version: 1,
            created_at: now,
            updated_at: now,
        }
    }

    pub fn transition_status(&mut self, new_status: OrderStatus) -> Result<()> {
        if !self.status.can_transition_to(new_status) {
            return Err(OrderError::InvalidStatusTransition {
                from: self.status,
                to: new_status,
            });
        }
        self.status = new_status;
        self.updated_at = Utc::now();
        self.version += 1;
        Ok(())
    }

    pub fn update_payment_status(&mut self, payment_status: OrderPaymentStatus) {
        self.payment_status = payment_status;
        self.updated_at = Utc::now();
        self.version += 1;
    }

    pub fn set_ticket_number(&mut self, ticket_number: String) {
        self.ticket_number = Some(ticket_number);
        self.updated_at = Utc::now();
        self.version += 1;
    }
}

/// Order line item — ONE Order decomposition (FR-ORD-02/04; EMD-style
/// ancillary line items). item_type is validated by the DB CHECK constraint,
/// kept as a free-form String in Rust to stay in sync with migration 0006.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderItem {
    pub id: Uuid,
    pub order_id: Uuid,
    pub item_type: String,
    pub product_id: Option<Uuid>,
    pub description: String,
    pub unit_amount: f64,
    pub quantity: i32,
    pub amount: f64,
    pub currency: String,
    pub metadata: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl OrderItem {
    pub fn new(
        order_id: Uuid,
        item_type: String,
        product_id: Option<Uuid>,
        description: String,
        unit_amount: f64,
        quantity: i32,
        amount: f64,
        currency: String,
        metadata: Value,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            order_id,
            item_type,
            product_id,
            description,
            unit_amount,
            quantity,
            amount,
            currency,
            metadata,
            created_at: now,
            updated_at: now,
        }
    }
}

/// Order offer linkage — connects an order to the accepted offer it was
/// created from (ONE Order semantic structure).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrderOffer {
    pub id: Uuid,
    pub order_id: Uuid,
    pub offer_id: Uuid,
    pub amount: f64,
    pub currency: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl OrderOffer {
    pub fn new(order_id: Uuid, offer_id: Uuid, amount: f64, currency: String) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            order_id,
            offer_id,
            amount,
            currency,
            created_at: now,
            updated_at: now,
        }
    }
}

/// Request to create an order
#[derive(Debug, Deserialize)]
pub struct OrderCreate {
    pub order_id: String,
    pub offer_id: Uuid,
    pub hold_id: Uuid,
    pub itinerary_legs: Vec<ItineraryLegCreate>,
    pub customer_id: Option<Uuid>,
    pub total_amount: f64,
    pub currency: String,
    pub passengers: Vec<PassengerCreate>,
}

/// Itinerary leg creation request
#[derive(Debug, Deserialize)]
pub struct ItineraryLegCreate {
    pub flight_id: Uuid,
    pub flight_number: String,
    pub departure_date: DateTime<Utc>,
    pub origin: String,
    pub destination: String,
    pub cabin: String,
    pub attribute_combination: BTreeMap<String, String>,
    pub seat_hold_id: Option<Uuid>,
}

/// Passenger creation request
#[derive(Debug, Deserialize)]
pub struct PassengerCreate {
    pub first_name: String,
    pub last_name: String,
    pub date_of_birth: Option<chrono::NaiveDate>,
    pub document_type: Option<String>,
    pub document_number: Option<String>,
    pub nationality: Option<String>,
    pub loyalty_number: Option<String>,
    pub loyalty_tier: Option<String>,
}
