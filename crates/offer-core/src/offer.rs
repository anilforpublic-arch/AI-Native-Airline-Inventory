//! Offer entity and related types
//! PRD §3.3, §5.2.6

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::component::{OfferComponent, OfferComponentType};
use crate::error::{OfferError, Result};

/// Offer status
/// PRD §3.3.3
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OfferStatus {
    Draft,
    Active,
    Accepted,
    Expired,
    Revoked,
}

impl OfferStatus {
    pub fn can_transition_to(&self, new: OfferStatus) -> bool {
        match (self, new) {
            (OfferStatus::Draft, OfferStatus::Active) => true,
            (OfferStatus::Draft, OfferStatus::Revoked) => true,
            (OfferStatus::Active, OfferStatus::Accepted) => true,
            (OfferStatus::Active, OfferStatus::Expired) => true,
            (OfferStatus::Active, OfferStatus::Revoked) => true,
            (OfferStatus::Accepted, OfferStatus::Expired) => true,
            _ => false,
        }
    }
}

/// Offer entity
/// PRD §5.2.6
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Offer {
    pub id: Uuid,
    pub offer_id: String,
    pub customer_id: Option<Uuid>,
    pub shopping_session_id: Option<Uuid>,
    pub total_price: f64,
    pub currency: String,
    pub components: Vec<OfferComponent>,
    pub validity_expires_at: DateTime<Utc>,
    pub status: OfferStatus,
    pub ai_personalization_score: Option<f64>,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Offer {
    pub fn new(
        offer_id: String,
        customer_id: Option<Uuid>,
        shopping_session_id: Option<Uuid>,
        currency: String,
        validity_expires_at: DateTime<Utc>,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            offer_id,
            customer_id,
            shopping_session_id,
            total_price: 0.0,
            currency,
            components: Vec::new(),
            validity_expires_at,
            status: OfferStatus::Draft,
            ai_personalization_score: None,
            version: 1,
            created_at: now,
            updated_at: now,
        }
    }

    pub fn add_component(&mut self, component: OfferComponent) {
        self.components.push(component);
        self.recalculate_total();
        self.updated_at = Utc::now();
        self.version += 1;
    }

    pub fn remove_component(&mut self, component_index: usize) -> Result<()> {
        if component_index >= self.components.len() {
            return Err(OfferError::ComponentNotFound(component_index));
        }
        self.components.remove(component_index);
        self.recalculate_total();
        self.updated_at = Utc::now();
        self.version += 1;
        Ok(())
    }

    pub fn recalculate_total(&mut self) {
        self.total_price = self
            .components
            .iter()
            .map(|c| c.price * c.quantity as f64)
            .sum();
    }

    pub fn is_valid(&self) -> bool {
        self.status == OfferStatus::Active && Utc::now() < self.validity_expires_at
    }

    pub fn transition_status(&mut self, new_status: OfferStatus) -> Result<()> {
        if !self.status.can_transition_to(new_status) {
            return Err(OfferError::InvalidStatusTransition {
                from: self.status,
                to: new_status,
            });
        }
        self.status = new_status;
        self.updated_at = Utc::now();
        self.version += 1;
        Ok(())
    }
}

/// Request to create an offer
#[derive(Debug, Deserialize)]
pub struct OfferCreate {
    pub offer_id: String,
    pub customer_id: Option<Uuid>,
    pub shopping_session_id: Option<Uuid>,
    pub currency: String,
    pub validity_expires_at: DateTime<Utc>,
    pub components: Vec<OfferComponentCreate>,
}

/// Component creation request
#[derive(Debug, Deserialize)]
pub struct OfferComponentCreate {
    pub component_type: OfferComponentType,
    pub product_code: String,
    pub quantity: u32,
    pub attributes: Option<BTreeMap<String, serde_json::Value>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use uuid::Uuid;

    fn test_component(quantity: u32, price: f64) -> OfferComponent {
        OfferComponent {
            id: Uuid::new_v4(),
            component_type: OfferComponentType::Ancillary,
            product_code: "BAG".into(),
            product_name: "Checked bag".into(),
            quantity,
            price,
            currency: "USD".into(),
            attributes: BTreeMap::new(),
            created_at: Utc::now(),
        }
    }

    #[test]
    fn recalculate_total_multiplies_by_quantity() {
        let mut offer = Offer::new(
            "OFFER-1".into(),
            None,
            None,
            "USD".into(),
            Utc::now() + chrono::Duration::days(1),
        );
        offer.add_component(test_component(2, 35.0));
        assert_eq!(offer.total_price, 70.0, "2 bags at $35 should total $70");
    }

    #[test]
    fn recalculate_total_single_quantity_unchanged() {
        let mut offer = Offer::new(
            "OFFER-2".into(),
            None,
            None,
            "USD".into(),
            Utc::now() + chrono::Duration::days(1),
        );
        offer.add_component(test_component(1, 35.0));
        assert_eq!(offer.total_price, 35.0, "1 bag at $35 should total $35");
    }
}
