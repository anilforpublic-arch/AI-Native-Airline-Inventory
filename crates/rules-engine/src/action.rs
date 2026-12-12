use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Action types for inventory and pricing domains
/// PRD §3.2.3: Actions: open/close/modify allocation (inventory); set price modifier (pricing)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    // Inventory domain actions
    #[serde(rename = "open_allocation")]
    OpenAllocation(InventoryAction),
    #[serde(rename = "close_allocation")]
    CloseAllocation(InventoryAction),
    #[serde(rename = "modify_allocation")]
    ModifyAllocation(InventoryAction),
    #[serde(rename = "set_capacity_cap")]
    SetCapacityCap(InventoryAction),

    // Pricing domain actions
    #[serde(rename = "set_price_modifier")]
    SetPriceModifier(PricingAction),
    #[serde(rename = "set_base_price")]
    SetBasePrice(PricingAction),
    #[serde(rename = "apply_discount")]
    ApplyDiscount(PricingAction),
    #[serde(rename = "apply_surcharge")]
    ApplySurcharge(PricingAction),
}

impl Action {
    pub fn action_type(&self) -> ActionType {
        match self {
            Action::OpenAllocation(_) => ActionType::OpenAllocation,
            Action::CloseAllocation(_) => ActionType::CloseAllocation,
            Action::ModifyAllocation(_) => ActionType::ModifyAllocation,
            Action::SetCapacityCap(_) => ActionType::SetCapacityCap,
            Action::SetPriceModifier(_) => ActionType::SetPriceModifier,
            Action::SetBasePrice(_) => ActionType::SetBasePrice,
            Action::ApplyDiscount(_) => ActionType::ApplyDiscount,
            Action::ApplySurcharge(_) => ActionType::ApplySurcharge,
        }
    }

    pub fn domain(&self) -> RuleDomain {
        match self {
            Action::OpenAllocation(_)
            | Action::CloseAllocation(_)
            | Action::ModifyAllocation(_)
            | Action::SetCapacityCap(_) => RuleDomain::Inventory,
            Action::SetPriceModifier(_)
            | Action::SetBasePrice(_)
            | Action::ApplyDiscount(_)
            | Action::ApplySurcharge(_) => RuleDomain::Pricing,
        }
    }
}

/// Action type enum for routing
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionType {
    OpenAllocation,
    CloseAllocation,
    ModifyAllocation,
    SetCapacityCap,
    SetPriceModifier,
    SetBasePrice,
    ApplyDiscount,
    ApplySurcharge,
}

impl ActionType {
    pub fn domain(&self) -> RuleDomain {
        match self {
            ActionType::OpenAllocation
            | ActionType::CloseAllocation
            | ActionType::ModifyAllocation
            | ActionType::SetCapacityCap => RuleDomain::Inventory,
            ActionType::SetPriceModifier
            | ActionType::SetBasePrice
            | ActionType::ApplyDiscount
            | ActionType::ApplySurcharge => RuleDomain::Pricing,
        }
    }
}

/// Rule domain discriminator
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleDomain {
    Inventory,
    Pricing,
}

/// Rule scope
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleScope {
    Flight,
    Route,
    Network,
    OdPair,
    CustomerSegment,
}

/// Inventory action parameters
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InventoryAction {
    /// Target: attribute combination to act on (null for pool)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute_combination: Option<BTreeMap<String, String>>,
    /// Cabin to apply to (required for inventory actions)
    pub cabin: String,
    /// For modify_allocation: new capacity (absolute or relative)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity: Option<i32>,
    /// For modify_allocation: percentage adjustment (-100 to 100)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity_pct: Option<i32>,
    /// For set_capacity_cap: max percentage of cabin capacity
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_capacity_pct: Option<u32>,
}

impl InventoryAction {
    pub fn open(cabin: String, attribute_combination: Option<BTreeMap<String, String>>) -> Self {
        Self {
            attribute_combination,
            cabin,
            capacity: None,
            capacity_pct: None,
            max_capacity_pct: None,
        }
    }

    pub fn close(cabin: String, attribute_combination: Option<BTreeMap<String, String>>) -> Self {
        Self {
            attribute_combination,
            cabin,
            capacity: Some(0),
            capacity_pct: None,
            max_capacity_pct: None,
        }
    }

    pub fn modify(
        cabin: String,
        attribute_combination: Option<BTreeMap<String, String>>,
        capacity: Option<i32>,
        capacity_pct: Option<i32>,
    ) -> Self {
        Self {
            attribute_combination,
            cabin,
            capacity,
            capacity_pct,
            max_capacity_pct: None,
        }
    }

    pub fn set_cap(cabin: String, max_capacity_pct: u32) -> Self {
        Self {
            attribute_combination: None,
            cabin,
            capacity: None,
            capacity_pct: None,
            max_capacity_pct: Some(max_capacity_pct),
        }
    }
}

/// Pricing action parameters
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PricingAction {
    /// Product code or attribute combination to apply pricing to
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute_combination: Option<BTreeMap<String, String>>,
    /// Price modifier: percentage (-100 to +1000) or absolute amount
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modifier_pct: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modifier_amount: Option<f64>,
    /// Currency for absolute amounts
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// Min/max price bounds
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_price: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_price: Option<f64>,
}

impl PricingAction {
    pub fn modifier(product_code: Option<String>, modifier_pct: i32) -> Self {
        Self {
            product_code,
            attribute_combination: None,
            modifier_pct: Some(modifier_pct),
            modifier_amount: None,
            currency: None,
            min_price: None,
            max_price: None,
        }
    }

    pub fn discount(product_code: Option<String>, discount_pct: u32) -> Self {
        Self {
            product_code,
            attribute_combination: None,
            modifier_pct: Some(-(discount_pct as i32)),
            modifier_amount: None,
            currency: None,
            min_price: None,
            max_price: None,
        }
    }

    pub fn surcharge(product_code: Option<String>, surcharge_pct: u32) -> Self {
        Self {
            product_code,
            attribute_combination: None,
            modifier_pct: Some(surcharge_pct as i32),
            modifier_amount: None,
            currency: None,
            min_price: None,
            max_price: None,
        }
    }

    pub fn set_base_price(product_code: String, amount: f64, currency: String) -> Self {
        Self {
            product_code: Some(product_code),
            attribute_combination: None,
            modifier_pct: None,
            modifier_amount: Some(amount),
            currency: Some(currency),
            min_price: None,
            max_price: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn inventory_action_serialization() {
        let mut attrs = BTreeMap::new();
        attrs.insert("refundable".to_string(), "true".to_string());

        let action = InventoryAction::open("Y".to_string(), Some(attrs));
        let json = serde_json::to_string(&action).unwrap();
        assert!(json.contains("cabin"));
        assert!(json.contains("Y"));
    }

    #[test]
    fn pricing_action_modifier() {
        let action = PricingAction::modifier(Some("ECON-FLEX".to_string()), 15);
        let json = serde_json::to_string(&action).unwrap();
        assert!(json.contains("modifier_pct"));
        assert!(json.contains("15"));
    }
}
