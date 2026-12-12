use crate::error::{ProductError, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Product category
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProductCategory {
    Fare,
    Ancillary,
    Bundle,
    Service,
}

impl ProductCategory {
    pub fn requires_capacity_cap(&self) -> bool {
        matches!(self, ProductCategory::Ancillary | ProductCategory::Service)
    }

    pub fn forbids_capacity_cap(&self) -> bool {
        matches!(self, ProductCategory::Fare)
    }
}

/// Product lifecycle state
/// PRD §3.1.1
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProductLifecycle {
    Draft,
    Active,
    Deprecated,
    Retired,
}

impl ProductLifecycle {
    pub fn can_transition_to(&self, new: ProductLifecycle) -> bool {
        match (self, new) {
            (ProductLifecycle::Draft, ProductLifecycle::Active) => true,
            (ProductLifecycle::Active, ProductLifecycle::Deprecated) => true,
            (ProductLifecycle::Deprecated, ProductLifecycle::Retired) => true,
            (ProductLifecycle::Draft, ProductLifecycle::Retired) => true, // abandon draft
            (ProductLifecycle::Active, ProductLifecycle::Retired) => true, // emergency retire
            _ => false,
        }
    }
}

/// Product entity
/// PRD §3.1.1, §5.2.1
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Product {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub category: ProductCategory,
    pub description: Option<String>,
    pub attributes: BTreeMap<String, serde_json::Value>,
    pub base_price: f64,
    pub currency: String,
    pub capacity_cap: Option<u32>,
    pub lifecycle: ProductLifecycle,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub created_by: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProductCreate {
    pub code: String,
    pub name: String,
    pub category: ProductCategory,
    pub description: Option<String>,
    pub attributes: BTreeMap<String, serde_json::Value>,
    pub base_price: f64,
    pub currency: String,
    pub capacity_cap: Option<u32>,
    pub created_by: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProductUpdate {
    pub name: Option<String>,
    pub description: Option<String>,
    pub attributes: Option<BTreeMap<String, serde_json::Value>>,
    pub base_price: Option<f64>,
    pub currency: Option<String>,
    pub capacity_cap: Option<u32>,
    pub lifecycle: Option<ProductLifecycle>,
    pub version: i64, // Required for optimistic locking
}

impl ProductCreate {
    pub fn validate(&self) -> Result<()> {
        if self.code.is_empty() {
            return Err(ProductError::InvalidCategory(
                "Product code cannot be empty".to_string(),
            ));
        }
        if self.name.is_empty() {
            return Err(ProductError::InvalidCategory(
                "Product name cannot be empty".to_string(),
            ));
        }
        if self.base_price < 0.0 {
            return Err(ProductError::InvalidCategory(
                "Base price cannot be negative".to_string(),
            ));
        }
        if self.currency.len() != 3 {
            return Err(ProductError::InvalidCategory(
                "Currency must be 3-letter ISO code".to_string(),
            ));
        }

        // Ancillaries and services require capacity_cap
        if self.category.requires_capacity_cap() && self.capacity_cap.is_none() {
            return Err(ProductError::MissingCapacityCap);
        }

        // Fares cannot have capacity_cap
        if self.category.forbids_capacity_cap() && self.capacity_cap.is_some() {
            return Err(ProductError::FareCannotHaveCapacityCap);
        }

        Ok(())
    }
}

impl ProductUpdate {
    pub fn validate(&self, current: &Product) -> Result<()> {
        if let Some(lifecycle) = self.lifecycle {
            if !current.lifecycle.can_transition_to(lifecycle) {
                return Err(ProductError::InvalidLifecycle(format!(
                    "Cannot transition from {:?} to {:?}",
                    current.lifecycle, lifecycle
                )));
            }
        }

        if let Some(price) = self.base_price {
            if price < 0.0 {
                return Err(ProductError::InvalidCategory(
                    "Base price cannot be negative".to_string(),
                ));
            }
        }

        if let Some(currency) = &self.currency {
            if currency.len() != 3 {
                return Err(ProductError::InvalidCategory(
                    "Currency must be 3-letter ISO code".to_string(),
                ));
            }
        }

        // Category-specific capacity_cap rules
        if let Some(_cap) = self.capacity_cap {
            if current.category.forbids_capacity_cap() {
                return Err(ProductError::FareCannotHaveCapacityCap);
            }
        }

        Ok(())
    }
}

impl Product {
    pub fn new(create: ProductCreate) -> Result<Self> {
        create.validate()?;
        Ok(Self {
            id: Uuid::new_v4(),
            code: create.code,
            name: create.name,
            category: create.category,
            description: create.description,
            attributes: create.attributes,
            base_price: create.base_price,
            currency: create.currency,
            capacity_cap: create.capacity_cap,
            lifecycle: ProductLifecycle::Draft,
            version: 1,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            created_by: create.created_by,
        })
    }

    pub fn apply_update(&mut self, update: ProductUpdate) -> Result<()> {
        update.validate(self)?;

        if update.version != self.version {
            return Err(ProductError::VersionConflict {
                expected: self.version,
                actual: update.version,
            });
        }

        if let Some(name) = update.name {
            self.name = name;
        }
        if let Some(description) = update.description {
            self.description = Some(description);
        }
        if let Some(attributes) = update.attributes {
            self.attributes = attributes;
        }
        if let Some(base_price) = update.base_price {
            self.base_price = base_price;
        }
        if let Some(currency) = update.currency {
            self.currency = currency;
        }
        if let Some(capacity_cap) = update.capacity_cap {
            self.capacity_cap = Some(capacity_cap);
        }
        if let Some(lifecycle) = update.lifecycle {
            self.lifecycle = lifecycle;
        }

        self.version += 1;
        self.updated_at = Utc::now();
        Ok(())
    }

    pub fn is_sellable(&self) -> bool {
        self.lifecycle == ProductLifecycle::Active && self.is_active()
    }

    // For compatibility with API
    pub fn is_active(&self) -> bool {
        self.lifecycle == ProductLifecycle::Active
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn create_fare_product() {
        let product = Product::new(ProductCreate {
            code: "ECON-FLEX".to_string(),
            name: "Economy Flexible".to_string(),
            category: ProductCategory::Fare,
            description: Some("Flexible economy fare".to_string()),
            attributes: {
                let mut m = BTreeMap::new();
                m.insert("refundable".to_string(), serde_json::json!(true));
                m.insert("fare_type".to_string(), serde_json::json!("flex"));
                m
            },
            base_price: 299.00,
            currency: "USD".to_string(),
            capacity_cap: None,
            created_by: None,
        })
        .unwrap();

        assert_eq!(product.category, ProductCategory::Fare);
        assert_eq!(product.lifecycle, ProductLifecycle::Draft);
        assert!(product.capacity_cap.is_none());
    }

    #[test]
    fn create_ancillary_product() {
        let product = Product::new(ProductCreate {
            code: "BAG-23KG".to_string(),
            name: "Checked Bag 23kg".to_string(),
            category: ProductCategory::Ancillary,
            description: Some("First checked bag up to 23kg".to_string()),
            attributes: BTreeMap::new(),
            base_price: 35.00,
            currency: "USD".to_string(),
            capacity_cap: Some(200),
            created_by: None,
        })
        .unwrap();

        assert_eq!(product.category, ProductCategory::Ancillary);
        assert_eq!(product.capacity_cap, Some(200));
    }

    #[test]
    fn fare_cannot_have_capacity_cap() {
        let result = Product::new(ProductCreate {
            code: "ECON-FLEX".to_string(),
            name: "Economy Flexible".to_string(),
            category: ProductCategory::Fare,
            description: None,
            attributes: BTreeMap::new(),
            base_price: 299.00,
            currency: "USD".to_string(),
            capacity_cap: Some(100),
            created_by: None,
        });
        assert!(matches!(
            result,
            Err(ProductError::FareCannotHaveCapacityCap)
        ));
    }

    #[test]
    fn ancillary_requires_capacity_cap() {
        let result = Product::new(ProductCreate {
            code: "BAG-23KG".to_string(),
            name: "Checked Bag".to_string(),
            category: ProductCategory::Ancillary,
            description: None,
            attributes: BTreeMap::new(),
            base_price: 35.00,
            currency: "USD".to_string(),
            capacity_cap: None,
            created_by: None,
        });
        assert!(matches!(result, Err(ProductError::MissingCapacityCap)));
    }

    #[test]
    fn lifecycle_transitions() {
        assert!(ProductLifecycle::Draft.can_transition_to(ProductLifecycle::Active));
        assert!(ProductLifecycle::Active.can_transition_to(ProductLifecycle::Deprecated));
        assert!(ProductLifecycle::Deprecated.can_transition_to(ProductLifecycle::Retired));
        assert!(!ProductLifecycle::Active.can_transition_to(ProductLifecycle::Draft));
        assert!(!ProductLifecycle::Retired.can_transition_to(ProductLifecycle::Active));
    }

    #[test]
    fn product_update_validation() {
        let mut product = Product::new(ProductCreate {
            code: "ECON-FLEX".to_string(),
            name: "Economy Flexible".to_string(),
            category: ProductCategory::Fare,
            description: None,
            attributes: BTreeMap::new(),
            base_price: 299.00,
            currency: "USD".to_string(),
            capacity_cap: None,
            created_by: None,
        })
        .unwrap();

        // Valid update
        let update = ProductUpdate {
            name: Some("Economy Flex".to_string()),
            description: None,
            attributes: None,
            base_price: Some(309.00),
            currency: None,
            capacity_cap: None,
            lifecycle: Some(ProductLifecycle::Active),
            version: 1,
        };
        assert!(product.apply_update(update).is_ok());
        assert_eq!(product.version, 2);
        assert_eq!(product.lifecycle, ProductLifecycle::Active);

        // Invalid version
        let update = ProductUpdate {
            name: None,
            description: None,
            attributes: None,
            base_price: None,
            currency: None,
            capacity_cap: None,
            lifecycle: None,
            version: 1, // Wrong version
        };
        assert!(matches!(
            product.apply_update(update),
            Err(ProductError::VersionConflict { .. })
        ));
    }
}
