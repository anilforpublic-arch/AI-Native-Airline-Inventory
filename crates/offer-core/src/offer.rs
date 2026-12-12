//! Offer entity and related types
//! PRD §3.3, §5.2.6

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::component::{FlightComponent, OfferComponent, OfferComponentType};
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
    /// Ordered itinerary legs (1..n); empty for legacy single-component offers.
    /// Defaulted so offer JSON stored before multi-leg offers existed still
    /// deserializes.
    #[serde(default)]
    pub itinerary_legs: Vec<FlightComponent>,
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
            itinerary_legs: Vec::new(),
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
    /// Ordered itinerary legs (1..n). Absent means legacy mode: the offer is
    /// built from `components` alone, exactly as before multi-leg offers.
    /// Present but empty is a validation error.
    #[serde(default)]
    pub itinerary_legs: Option<Vec<FlightComponent>>,
    pub components: Vec<OfferComponentCreate>,
}

/// Component creation request
#[derive(Debug, Deserialize)]
pub struct OfferComponentCreate {
    pub component_type: OfferComponentType,
    pub product_code: String,
    pub quantity: u32,
    pub attributes: Option<BTreeMap<String, serde_json::Value>>,
    /// 0-based position in `itinerary_legs` this component is tied to;
    /// absent/null means the component applies to the whole itinerary.
    /// Supplying it without legs, or pointing past the last leg, is a
    /// validation error.
    #[serde(default)]
    pub leg_index: Option<usize>,
}

/// Validate the legs-mode creation rules that need no store access.
/// `None` legs means legacy mode, where any `leg_index` is rejected.
/// Returns `OfferError::Validation` on the first violation.
pub fn validate_offer_create(req: &OfferCreate) -> Result<()> {
    match &req.itinerary_legs {
        None => {
            if req.components.iter().any(|c| c.leg_index.is_some()) {
                return Err(OfferError::Validation(
                    "leg_index supplied without itinerary_legs".to_string(),
                ));
            }
        }
        Some(legs) => {
            if legs.is_empty() {
                return Err(OfferError::Validation(
                    "itinerary_legs must contain at least one leg".to_string(),
                ));
            }
            for pair in legs.windows(2) {
                if pair[0].destination != pair[1].origin {
                    return Err(OfferError::Validation(format!(
                        "broken route chain: leg destination {} does not match next leg origin {}",
                        pair[0].destination, pair[1].origin
                    )));
                }
            }
            for comp in &req.components {
                if comp.component_type == OfferComponentType::Flight {
                    return Err(OfferError::Validation(
                        "flight components are generated from itinerary_legs; \
                         do not supply one in components"
                            .to_string(),
                    ));
                }
                if let Some(idx) = comp.leg_index {
                    if idx >= legs.len() {
                        return Err(OfferError::Validation(format!(
                            "component leg_index {idx} out of range for {} leg(s)",
                            legs.len()
                        )));
                    }
                }
            }
        }
    }
    Ok(())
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
            leg_index: None,
            flight_id: None,
            flight_number: None,
            departure_date: None,
            origin: None,
            destination: None,
            cabin: None,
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

    fn test_leg(flight_number: &str, origin: &str, destination: &str) -> FlightComponent {
        use chrono::TimeZone;
        FlightComponent {
            flight_id: Uuid::new_v4(),
            flight_number: flight_number.into(),
            departure_date: Utc.with_ymd_and_hms(2030, 6, 1, 8, 0, 0).unwrap(),
            origin: origin.into(),
            destination: destination.into(),
            cabin: "Y".into(),
            attribute_combination: BTreeMap::new(),
        }
    }

    fn legacy_create() -> OfferCreate {
        OfferCreate {
            offer_id: "OFFER-LEGACY".into(),
            customer_id: None,
            shopping_session_id: None,
            currency: "USD".into(),
            validity_expires_at: Utc::now() + chrono::Duration::days(1),
            itinerary_legs: None,
            components: vec![OfferComponentCreate {
                component_type: OfferComponentType::Flight,
                product_code: "ECON-FLEX".into(),
                quantity: 1,
                attributes: None,
                leg_index: None,
            }],
        }
    }

    #[test]
    fn validate_legacy_payload_without_legs_ok() {
        assert!(validate_offer_create(&legacy_create()).is_ok());
    }

    #[test]
    fn validate_multi_leg_chain_ok() {
        let mut req = legacy_create();
        req.itinerary_legs = Some(vec![
            test_leg("AA100", "JFK", "ORD"),
            test_leg("AA200", "ORD", "DEN"),
        ]);
        req.components = vec![OfferComponentCreate {
            component_type: OfferComponentType::Ancillary,
            product_code: "MEAL".into(),
            quantity: 1,
            attributes: None,
            leg_index: Some(1),
        }];
        assert!(validate_offer_create(&req).is_ok());
    }

    #[test]
    fn validate_rejects_empty_legs() {
        let mut req = legacy_create();
        req.itinerary_legs = Some(vec![]);
        req.components = vec![];
        assert!(matches!(
            validate_offer_create(&req),
            Err(OfferError::Validation(_))
        ));
    }

    #[test]
    fn validate_rejects_broken_route_chain() {
        let mut req = legacy_create();
        req.itinerary_legs = Some(vec![
            test_leg("AA100", "JFK", "ORD"),
            test_leg("AA300", "DEN", "LAX"),
        ]);
        req.components = vec![];
        assert!(matches!(
            validate_offer_create(&req),
            Err(OfferError::Validation(_))
        ));
    }

    #[test]
    fn validate_rejects_dangling_leg_index() {
        let mut req = legacy_create();
        req.itinerary_legs = Some(vec![
            test_leg("AA100", "JFK", "ORD"),
            test_leg("AA200", "ORD", "DEN"),
        ]);
        req.components = vec![OfferComponentCreate {
            component_type: OfferComponentType::Ancillary,
            product_code: "MEAL".into(),
            quantity: 1,
            attributes: None,
            leg_index: Some(5),
        }];
        assert!(matches!(
            validate_offer_create(&req),
            Err(OfferError::Validation(_))
        ));
    }

    #[test]
    fn validate_rejects_leg_index_without_legs() {
        let mut req = legacy_create();
        req.components[0].component_type = OfferComponentType::Ancillary;
        req.components[0].leg_index = Some(0);
        assert!(matches!(
            validate_offer_create(&req),
            Err(OfferError::Validation(_))
        ));
    }

    #[test]
    fn validate_rejects_client_flight_component_with_legs() {
        let mut req = legacy_create();
        req.itinerary_legs = Some(vec![test_leg("AA100", "JFK", "ORD")]);
        // legacy_create carries a flight component; legs mode must reject it.
        assert!(matches!(
            validate_offer_create(&req),
            Err(OfferError::Validation(_))
        ));
    }

    #[test]
    fn legacy_component_json_deserializes_without_new_fields() {
        // Component JSON as stored before multi-leg offers existed.
        let old_json = r#"{
            "id": "00000000-0000-4000-8000-000000000001",
            "component_type": "flight",
            "product_code": "ECON-FLEX",
            "product_name": "Economy Flex",
            "quantity": 1,
            "price": 100.0,
            "currency": "USD",
            "attributes": {},
            "created_at": "2030-01-01T00:00:00Z"
        }"#;
        let component: OfferComponent = serde_json::from_str(old_json).unwrap();
        assert_eq!(component.leg_index, None);
        assert_eq!(component.flight_id, None);
    }

    #[test]
    fn legacy_offer_json_deserializes_without_itinerary_legs() {
        let old_json = r#"{
            "id": "00000000-0000-4000-8000-000000000002",
            "offer_id": "OFFER-OLD",
            "customer_id": null,
            "shopping_session_id": null,
            "total_price": 0.0,
            "currency": "USD",
            "components": [],
            "validity_expires_at": "2030-01-01T00:00:00Z",
            "status": "active",
            "ai_personalization_score": null,
            "version": 1,
            "created_at": "2030-01-01T00:00:00Z",
            "updated_at": "2030-01-01T00:00:00Z"
        }"#;
        let offer: Offer = serde_json::from_str(old_json).unwrap();
        assert!(offer.itinerary_legs.is_empty());
    }
}
